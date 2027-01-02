// SPDX-License-Identifier: GPL-3.0-only
//! Passive SNI client for the compositor's existing watcher. It never exports
//! an object, claims a name, starts a service, or calls an item action.
use super::{
    model::{MAX_TRAY, TrayKey},
    tray::{self, Observation, Presented, RawPixmap},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use zbus::{
    Connection, Message,
    fdo::DBusProxy,
    message::Type,
    names::BusName,
    zvariant::{ObjectPath, OwnedValue, Value},
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const MAX_REGISTERED_BYTES: usize = 64 * 1024;
const MAX_ITEM_REPLY: usize = 4 * 1024 * 1024;
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

mod signals;
pub(super) use signals::TrayLiveness;
pub use signals::{TrayChange, TraySignals};

type Properties = HashMap<String, OwnedValue>;
type Pixels = Vec<(i32, i32, Vec<u8>)>;

/// Installed on the same bus as normal Shell startup. A request is inert
/// until the Panel host actually reads it. No second connection or watcher.
pub struct TraySource {
    _lifetime: async_channel::Sender<()>,
    retired: async_channel::Receiver<()>,
    bus: Connection,
    identity: Arc<()>,
    epoch: u64,
    signals: std::sync::Weak<signals::SignalLease>,
    signal_lifetime: Option<async_channel::Sender<()>>,
    signal_setup: signals::SetupGate,
    targets: Option<Targets>,
    pending: Option<PendingRead>,
}
/// A read is tied to its source and cannot be applied after a later read
/// or host invalidation. Only display metadata leaves this adapter.
struct PendingRead {
    targets: Arc<Mutex<Targets>>,
    _cancellation: async_channel::Sender<()>,
}

pub struct TrayRead {
    retired: async_channel::Receiver<()>,
    cancelled: async_channel::Receiver<()>,
    subscription: Option<async_channel::Receiver<()>>,
    bus: Connection,
    identity: Arc<()>,
    epoch: u64,
    targets: Arc<Mutex<Targets>>,
}
#[derive(Default)]
struct Targets {
    watcher: String,
    services: HashSet<String>,
    items: HashSet<(String, String)>,
}
struct Sample {
    targets: Targets,
    rows: Vec<Presented>,
}
pub struct TrayResult {
    subscription: Option<async_channel::Receiver<()>>,
    identity: Arc<()>,
    epoch: u64,
    sample: Option<Sample>,
}
/// A superseded or foreign completion is ignored, never treated as an empty
/// or unavailable tray that could replace a newer successful observation.
#[derive(Debug, Eq, PartialEq)]
pub struct Superseded;
impl TraySource {
    pub(crate) fn new(bus: Connection) -> Self {
        let (lifetime, retired) = async_channel::bounded(1);
        Self {
            _lifetime: lifetime,
            retired,
            bus,
            identity: Arc::new(()),
            epoch: 0,
            signals: Default::default(),
            signal_lifetime: None,
            signal_setup: signals::SetupGate::new(),
            targets: None,
            pending: None,
        }
    }
    pub fn begin(&mut self) -> Option<TrayRead> {
        self.invalidate();
        if self.epoch == u64::MAX || self.bus.is_closed() {
            return None;
        }
        let targets = Arc::new(Mutex::new(Targets::default()));
        let (cancellation, cancelled) = async_channel::bounded(1);
        self.pending = Some(PendingRead {
            targets: targets.clone(),
            _cancellation: cancellation,
        });
        Some(TrayRead {
            retired: self.retired.clone(),
            cancelled,
            subscription: self.signals.upgrade().map(|s| s.stop.clone()),
            targets,
            bus: self.bus.clone(),
            identity: self.identity.clone(),
            epoch: self.epoch,
        })
    }
    /// Retire a pending observation, e.g. on loss of the Panel host/session.
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.pending = None;
    }
    /// Scope replacement/loss invalidates in-flight reads and the exact
    /// subscription. The same source may later serve another admitted scope.
    pub(crate) fn retire_scope(&mut self) {
        self.invalidate();
        self.targets = None;
        if let Some(lease) = self.signals.upgrade() {
            lease.retire();
        }
        self.signals = Default::default();
        self.signal_lifetime.take();
    }
    /// No actions or item addresses are exported. None means withhold/clear
    /// the tray; an absent watcher is not a known empty tray.
    pub fn finish(&mut self, result: TrayResult) -> Result<Option<Vec<Presented>>, Superseded> {
        if !Arc::ptr_eq(&self.identity, &result.identity) || self.epoch != result.epoch {
            return Err(Superseded);
        }
        self.pending = None;
        let sample = result.sample.filter(|_| {
            !self.bus.is_closed() && result.subscription.as_ref().is_none_or(|s| !s.is_closed())
        });
        let (targets, rows) = sample.map(|s| (s.targets, s.rows)).unzip();
        self.targets = targets;
        Ok(rows)
    }
}
impl Drop for TraySource {
    fn drop(&mut self) {
        self.retire_scope();
    }
}
impl TrayRead {
    pub async fn read(self) -> TrayResult {
        // None of these clocks or cancellation sources issues another read.
        // Cancelling a consumed or superseded ticket closes its own receiver,
        // while source/signal-scope replacement and transport loss also wake it.
        let cancel = async {
            futures_lite::future::or(
                async {
                    let _ = self.retired.recv().await;
                },
                futures_lite::future::or(
                    async {
                        let _ = self.cancelled.recv().await;
                    },
                    futures_lite::future::or(
                        async {
                            if let Some(stop) = &self.subscription {
                                let _ = stop.recv().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        },
                        self.bus.closed(),
                    ),
                ),
            )
            .await;
            None
        };
        let sample = futures_lite::future::or(
            cancel,
            futures_lite::future::or(snapshot(&self.bus, self.epoch, &self.targets), async {
                async_io::Timer::after(Duration::from_secs(3)).await;
                None
            }),
        )
        .await;
        TrayResult {
            subscription: self.subscription,
            identity: self.identity,
            epoch: self.epoch,
            sample,
        }
    }
}

fn registration(wire: &str) -> Option<(&str, &str)> {
    if wire.len() > 1024 {
        return None;
    }
    let (service, path) = wire
        .find('/')
        .map_or((wire, ITEM_PATH), |n| wire.split_at(n));
    BusName::try_from(service).ok()?;
    ObjectPath::try_from(path).ok()?;
    Some((service, path))
}

fn bounded_reply(message: &Message, owner: &str, client: &str, limit: usize) -> bool {
    let h = message.header();
    h.message_type() == Type::MethodReturn
        && h.sender().is_some_and(|s| s.as_str() == owner)
        && h.destination().is_some_and(|s| s.as_str() == client)
        && h.unix_fds().unwrap_or(0) == 0
        && message.body().len() <= limit
}

fn complete<T>(msg: &Message) -> Option<T>
where
    T: for<'de> zbus::zvariant::DynamicDeserialize<'de>,
{
    let body = msg.body();
    let (value, consumed) = body
        .data()
        .deserialize_for_dynamic_signature(body.signature())
        .ok()?;
    (consumed == body.len()).then_some(value)
}
async fn owner(proxy: &DBusProxy<'_>, service: &str) -> Option<String> {
    let name = proxy
        .get_name_owner(BusName::try_from(service).ok()?)
        .await
        .ok()?;
    name.as_str().starts_with(':').then(|| name.to_string())
}

async fn roster(bus: &Connection, watcher: &str, client: &str) -> Option<Vec<String>> {
    let msg = bus
        .call_method(
            Some(watcher),
            WATCHER_PATH,
            Some(PROPERTIES),
            "Get",
            &(WATCHER, "RegisteredStatusNotifierItems"),
        )
        .await
        .ok()?;
    if !bounded_reply(&msg, watcher, client, MAX_REGISTERED_BYTES) {
        return None;
    }
    let property: OwnedValue = complete(&msg)?;
    let Value::Array(values) = &*property else {
        return None;
    };
    if values.len() > MAX_TRAY {
        return None;
    }
    Vec::<String>::try_from(property).ok()
}

fn pixels(p: Option<OwnedValue>) -> Option<Pixels> {
    let Some(p) = p else { return Some(Vec::new()) };
    let Value::Array(values) = &*p else {
        return None;
    };
    if values.len() > 16 {
        return None;
    }
    Vec::try_from(p).ok()
}
fn raw(p: &Pixels) -> Vec<RawPixmap<'_>> {
    p.iter()
        .map(|(width, height, bytes)| RawPixmap {
            width: *width,
            height: *height,
            argb: bytes,
        })
        .collect()
}
fn text(p: &Properties, name: &str) -> Option<String> {
    match p.get(name) {
        None => Some(String::new()),
        Some(v) => <&str>::try_from(v)
            .ok()
            .filter(|s| s.len() <= 512)
            .map(str::to_owned),
    }
}

fn project(key: TrayKey, mut p: Properties) -> Option<Option<Presented>> {
    if p.len() > 128 {
        return None;
    }
    let icons = pixels(p.remove("IconPixmap"))?;
    let attention = pixels(p.remove("AttentionIconPixmap"))?;
    let mut rows = tray::project(&[Observation {
        key,
        title: &text(&p, "Title")?,
        id: &text(&p, "Id")?,
        status: &text(&p, "Status")?,
        icon_name: &text(&p, "IconName")?,
        attention_icon_name: &text(&p, "AttentionIconName")?,
        icons: &raw(&icons),
        attention_icons: &raw(&attention),
    }])
    .ok()?;
    Some(rows.pop())
}

async fn snapshot(bus: &Connection, epoch: u64, reading: &Mutex<Targets>) -> Option<Sample> {
    let client = bus.unique_name()?.as_str();
    let proxy = DBusProxy::new(bus).await.ok()?;
    let watcher = owner(&proxy, WATCHER).await?;
    reading.lock().ok()?.watcher = watcher.clone();
    let registered = roster(bus, &watcher, client).await?;
    let mut used = 0usize;
    let mut seen = HashSet::new();
    let mut pins = Vec::with_capacity(registered.len());
    let mut services = HashSet::new();
    let mut rows = Vec::new();
    for (index, wire) in registered.iter().enumerate() {
        let Some((service, path)) = registration(wire) else {
            continue;
        };
        reading.lock().ok()?.services.insert(service.to_owned());
        services.insert(service.to_owned());
        let Some(unique) = owner(&proxy, service).await else {
            continue;
        };
        {
            let mut current = reading.lock().ok()?;
            current.services.insert(unique.clone());
            current.items.insert((unique.clone(), path.to_owned()));
        }
        services.insert(unique.clone());
        if !seen.insert((unique.clone(), path.to_owned())) {
            continue;
        }
        // One slow or shutting-down item must not consume the entire snapshot
        // deadline and withdraw unrelated responsive applications.
        let Some(msg) = futures_lite::future::or(
            async {
                bus.call_method(
                    Some(unique.as_str()),
                    path,
                    Some(PROPERTIES),
                    "GetAll",
                    &(ITEM,),
                )
                .await
                .ok()
            },
            async {
                async_io::Timer::after(Duration::from_millis(250)).await;
                None
            },
        )
        .await
        else {
            continue;
        };
        used = used.checked_add(msg.body().len())?;
        if used > MAX_BATCH_BYTES {
            return None;
        }
        if !bounded_reply(&msg, &unique, client, MAX_ITEM_REPLY) {
            continue;
        }
        let item = complete(&msg)
            .and_then(|p| {
                project(
                    TrayKey {
                        service_epoch: epoch,
                        binding: index as u64 + 1,
                    },
                    p,
                )
            })
            .flatten();
        if let Some(row) = item {
            rows.push(row)
        }
        pins.push((service, unique));
    }
    // An address may be a well-known service alias. Do not publish an old
    // owner's pixels as its replacement; never address the alias directly.
    for (service, unique) in pins {
        if owner(&proxy, service).await? != unique {
            return None;
        }
    }
    if roster(bus, &watcher, client).await? != registered
        || owner(&proxy, WATCHER).await? != watcher
    {
        return None;
    }
    Some(Sample {
        targets: Targets {
            watcher,
            services,
            items: seen,
        },
        rows,
    })
}

/// In-memory peer fixture: no real session bus, names, watcher or host
/// actions. Inject only test visual data into the exact already-issued read.
#[cfg(all(test, feature = "dbus-tests"))]
pub(super) mod local_fixture {
    use super::*;
    use zbus::{
        Guid,
        connection::{Builder, socket::Channel},
    };

    pub async fn pair() -> (Connection, Connection) {
        let (a, b) = Channel::pair();
        let guid = Guid::generate();
        let peer = Builder::authenticated_socket(a, guid.clone())
            .unwrap()
            .p2p()
            .unique_name(":1.70")
            .unwrap()
            .build()
            .await
            .unwrap();
        let client = Builder::authenticated_socket(b, guid)
            .unwrap()
            .p2p()
            .unique_name(":1.71")
            .unwrap()
            .build()
            .await
            .unwrap();
        (peer, client)
    }
    pub fn visual_sample(read: TrayRead, rows: Vec<Presented>) -> TrayResult {
        TrayResult {
            subscription: read.subscription,
            identity: read.identity,
            epoch: read.epoch,
            sample: Some(Sample {
                targets: Targets::default(),
                rows,
            }),
        }
    }
}

#[cfg(test)]
#[path = "tray_source_tests.rs"]
mod tests;
