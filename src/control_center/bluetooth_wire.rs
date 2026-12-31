// SPDX-License-Identifier: GPL-3.0-only
// Behavior derived from Lawn Framework and Cutefish BSD-3-Clause sources;
// original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! Passive BlueZ observation only. Exact source ownership/wire:
//! lawn-framework 163eb81c3984c151a5fc17383f49eed56ea42f8c,
//! clients/bluez/{mod,object}.rs; Cutefish SessionServices PairedDevices
//! projection. Existing shared system Connection and verified unique owner
//! supplied by host. No Manager::shared/new, agent, rfkill, discovery,
//! connect, power, pairing, GATT, persistence or background connection.
use super::{
    adapters::Bus,
    observations::{BookError, Domain, ObservationBook, OwnerPin, ReadLease, ReadTicket, Update},
    state::{
        BluetoothDevice, BluetoothState, MAX_PATH_BYTES, MAX_ROWS, MAX_TEXT_BYTES, ServiceState,
    },
    wire_client::SubmitError,
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
};
use zbus::{
    Connection, Message,
    message::Type,
    names::OwnedUniqueName,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

pub const SERVICE: &str = "org.bluez";
pub const ROOT: &str = "/";
pub const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const ADAPTER: &str = "org.bluez.Adapter1";
pub const DEVICE: &str = "org.bluez.Device1";
pub const BATTERY: &str = "org.bluez.Battery1";
pub const READ_DEADLINE_MS: u64 = 25_000;
const MAX_REPLY_BYTES: usize = 512 * 1024;
const MAX_SIGNAL_BYTES: usize = 64 * 1024;
const MAX_OBJECTS: usize = 512;
const MAX_INTERFACES: usize = 32;
const MAX_PROPERTIES: usize = 128;
const MAX_ALL_PROPERTIES: usize = 4096;
const MAX_MEMBER_BYTES: usize = 255;
type Properties = BTreeMap<String, OwnedValue>;
type Interfaces = BTreeMap<String, Properties>;
type ManagedObjects = HashMap<OwnedObjectPath, Interfaces>;
/// Host-owned locale comparison; None uses deterministic lexical order.
pub type NameComparator<'a> = dyn Fn(&str, &str) -> Ordering + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Malformed,
    Limit,
    Transport,
    Deadline,
    Revoked,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Decoded(BluetoothState),
    Unknown(ReadFailure),
}
pub struct BluetoothRead(ReadLease);
pub struct BluetoothReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
}
impl BluetoothReadResult {
    /// Only diagnostic/read-only projection until the exact current ticket
    /// is accepted into the book. Do not log paired names or object paths.
    pub fn status(&self) -> &ReadStatus {
        &self.status
    }

    pub fn finish(self, book: &mut ObservationBook) -> Result<bool, BookError> {
        self.finish_with_order(book, None)
    }

    /// Source DevicesModel uses connected-first, the host's existing locale
    /// comparator, then stable object-path tie break. No separate locale/
    /// event-loop dependency. Lexical comparison is the deterministic fallback.
    pub fn finish_with_order(
        self,
        book: &mut ObservationBook,
        compare: Option<&NameComparator<'_>>,
    ) -> Result<bool, BookError> {
        if !book.ticket_current(self.ticket) {
            return Ok(false);
        }
        let update = match self.status {
            ReadStatus::Decoded(mut observed) => {
                sort_devices(&mut observed.devices, compare);
                Update::Bluetooth(observed)
            }
            ReadStatus::Unknown(_) => Update::Unavailable(Domain::Bluetooth),
        };
        book.finish_read(self.ticket, update)
    }
}

fn bounded_text(s: &str, limit: usize) -> bool {
    s.len() <= limit && !s.contains('\0')
}
fn relevant(iface: &str) -> bool {
    matches!(iface, ADAPTER | DEVICE | BATTERY)
}
fn bluez_path(path: &str) -> bool {
    path.starts_with("/org/bluez/") && super::state::object_path(path)
}
fn map_shape(interfaces: &Interfaces) -> Result<usize, ReadFailure> {
    if interfaces.len() > MAX_INTERFACES {
        return Err(ReadFailure::Limit);
    }
    let mut total = 0usize;
    for (iface, props) in interfaces {
        if !bounded_text(iface, MAX_MEMBER_BYTES) || props.len() > MAX_PROPERTIES {
            return Err(ReadFailure::Limit);
        }
        if props.keys().any(|key| !bounded_text(key, MAX_MEMBER_BYTES)) {
            return Err(ReadFailure::Limit);
        }
        total = total.checked_add(props.len()).ok_or(ReadFailure::Limit)?;
    }
    Ok(total)
}
fn required_bool(p: &Properties, key: &str) -> Result<bool, ReadFailure> {
    bool::try_from(p.get(key).ok_or(ReadFailure::Malformed)?).map_err(|_| ReadFailure::Malformed)
}
fn optional_string<'a>(p: &'a Properties, key: &str) -> Result<&'a str, ReadFailure> {
    let Some(value) = p.get(key) else {
        return Ok("");
    };
    let value = <&str>::try_from(value).map_err(|_| ReadFailure::Malformed)?;
    if !bounded_text(value, MAX_TEXT_BYTES) {
        return Err(ReadFailure::Limit);
    }
    Ok(value)
}
fn paired_title(p: &Properties) -> Result<String, ReadFailure> {
    // Source Alias, then Name, then Address. Never inspect/copy name or
    // address until the device was proved paired on a current adapter.
    for key in ["Alias", "Name", "Address"] {
        let value = optional_string(p, key)?;
        if !value.is_empty() {
            return Ok(value.to_owned());
        }
    }
    Ok(String::new())
}
fn paired_icon(p: &Properties) -> Result<String, ReadFailure> {
    let icon = optional_string(p, "Icon")?;
    if !icon.is_empty()
        && icon != "."
        && icon != ".."
        && icon
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        Ok(icon.to_owned())
    } else {
        Ok("bluetooth".into())
    }
}
fn battery(interfaces: &Interfaces) -> Result<i32, ReadFailure> {
    let Some(p) = interfaces.get(BATTERY).and_then(|p| p.get("Percentage")) else {
        return Ok(-1);
    };
    let value = u8::try_from(p).map_err(|_| ReadFailure::Malformed)?;
    if value > 100 {
        return Err(ReadFailure::Malformed);
    }
    Ok(i32::from(value))
}
fn sort_devices(devices: &mut [BluetoothDevice], compare: Option<&NameComparator<'_>>) {
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| compare.map_or_else(|| a.name.cmp(&b.name), |f| f(&a.name, &b.name)))
            .then_with(|| a.path.cmp(&b.path))
    });
}

fn project(objects: ManagedObjects) -> Result<BluetoothState, ReadFailure> {
    if objects.len() > MAX_OBJECTS {
        return Err(ReadFailure::Limit);
    }
    let mut total = 0usize;
    let mut adapters = BTreeSet::new();
    let mut powered = false;
    for (path, ifaces) in &objects {
        let path = path.as_str();
        if !bounded_text(path, MAX_PATH_BYTES) {
            return Err(ReadFailure::Limit);
        }
        total = total
            .checked_add(map_shape(ifaces)?)
            .filter(|n| *n <= MAX_ALL_PROPERTIES)
            .ok_or(ReadFailure::Limit)?;
        if let Some(properties) = ifaces.get(ADAPTER) {
            if !bluez_path(path) {
                return Err(ReadFailure::Malformed);
            }
            powered |= required_bool(properties, "Powered")?;
            adapters.insert(path);
        }
    }
    let mut observed = BluetoothState {
        available: !adapters.is_empty(),
        enabled: powered,
        read_only: true,
        devices: Vec::new(),
    };
    for (path, ifaces) in &objects {
        let Some(p) = ifaces.get(DEVICE) else {
            continue;
        };
        if !bluez_path(path.as_str()) {
            return Err(ReadFailure::Malformed);
        }
        if !required_bool(p, "Paired")? {
            continue;
        }
        let adapter = <&ObjectPath<'_>>::try_from(p.get("Adapter").ok_or(ReadFailure::Malformed)?)
            .map_err(|_| ReadFailure::Malformed)?;
        if !bounded_text(adapter.as_str(), MAX_PATH_BYTES) {
            return Err(ReadFailure::Limit);
        }
        // A stale or unrelated adapter object is never a device row.
        if !adapters.contains(adapter.as_str()) {
            continue;
        }
        if observed.devices.len() >= MAX_ROWS {
            return Err(ReadFailure::Limit);
        }
        observed.devices.push(BluetoothDevice {
            path: path.to_string(),
            name: paired_title(p)?,
            icon: paired_icon(p)?,
            connected: required_bool(p, "Connected")?,
            // Busy belongs to the interactive framework owner, which this
            // passive projection never creates. read_only disables controls;
            // this field does not represent remote operation-idle proof.
            busy: false,
            battery_percentage: battery(ifaces)?,
        });
    }
    sort_devices(&mut observed.devices, None);
    // Validate the exact bounded projection before publication, including
    // aggregate text budget. Move rather than clone the selected rows.
    let mut candidate = ServiceState {
        bluetooth: Some(observed),
        ..Default::default()
    };
    candidate.validate().map_err(|e| match e {
        super::state::ObservationError::TextLimit | super::state::ObservationError::TooManyRows => {
            ReadFailure::Limit
        }
        _ => ReadFailure::Malformed,
    })?;
    candidate.bluetooth.take().ok_or(ReadFailure::Malformed)
}
fn decode_reply(message: &Message) -> ReadStatus {
    let body = message.body();
    // Bound already-received bytes before map deserialization. This is not
    // a claim about transport preallocation or duplicate wire dictionary keys.
    if body.len() > MAX_REPLY_BYTES {
        return ReadStatus::Unknown(ReadFailure::Limit);
    }
    let result = body
        .deserialize::<ManagedObjects>()
        .map_err(|_| ReadFailure::Malformed)
        .and_then(project);
    match result {
        Ok(s) => ReadStatus::Decoded(s),
        Err(e) => ReadStatus::Unknown(e),
    }
}

/// Only the shared host owner watcher can supply a verified unique name on
/// the same existing system connection. Local pin/name checks alone do not
/// authenticate service identity or grant device actions.
pub struct BluetoothBinding<'a> {
    connection: &'a Connection,
    owner: OwnerPin,
    destination: OwnedUniqueName,
}
impl<'a> BluetoothBinding<'a> {
    pub fn from_verified_owner(
        connection: &'a Connection,
        book: &ObservationBook,
        owner: OwnerPin,
        bus: Bus,
        service: &str,
        destination: &str,
    ) -> Result<Self, SubmitError> {
        if owner.domain() != Domain::Bluetooth
            || bus != Bus::System
            || service != SERVICE
            || destination.len() > MAX_MEMBER_BYTES
            || !destination.starts_with(':')
        {
            return Err(SubmitError::BindingMismatch);
        }
        if !book.owner_is_current(owner) {
            return Err(SubmitError::Stale);
        }
        if connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let destination = OwnedUniqueName::try_from(destination.to_owned())
            .map_err(|_| SubmitError::BindingMismatch)?;
        Ok(Self {
            connection,
            owner,
            destination,
        })
    }
    pub fn prepare_read(
        &self,
        book: &mut ObservationBook,
        ticket: ReadTicket,
    ) -> Result<BluetoothRead, SubmitError> {
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        book.start_transport_read(ticket)
            .map(BluetoothRead)
            .ok_or(SubmitError::Stale)
    }
    pub async fn read(
        &self,
        read: BluetoothRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<BluetoothReadResult, SubmitError> {
        let lease = read.0;
        let ticket = lease.ticket();
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let status = if !lease.is_current() {
            ReadStatus::Unknown(ReadFailure::Revoked)
        } else if self.connection.is_closed() {
            ReadStatus::Unknown(ReadFailure::Transport)
        } else {
            futures_lite::future::or(
                async {
                    lease.revoked().await;
                    ReadStatus::Unknown(ReadFailure::Revoked)
                },
                futures_lite::future::or(
                    async {
                        deadline.await;
                        ReadStatus::Unknown(ReadFailure::Deadline)
                    },
                    async {
                        match self
                            .connection
                            .call_method(
                                Some(self.destination.as_str()),
                                ROOT,
                                Some(OBJECT_MANAGER),
                                "GetManagedObjects",
                                &(),
                            )
                            .await
                        {
                            Ok(reply) => decode_reply(&reply),
                            Err(_) => ReadStatus::Unknown(ReadFailure::Transport),
                        }
                    },
                ),
            )
            .await
        };
        let status = if lease.is_current() {
            status
        } else {
            ReadStatus::Unknown(ReadFailure::Revoked)
        };
        Ok(BluetoothReadResult { ticket, status })
    }
    /// Source signals are invalidations, never new state. The shared host
    /// installs owner-scoped matches before reads and delivers arrival order.
    /// Malformed authenticated relevant envelopes conservatively requery;
    /// unrelated GATT/property events cannot manufacture a state update.
    pub fn changed(
        &self,
        book: &mut ObservationBook,
        message: &Message,
    ) -> Result<Option<ReadTicket>, BookError> {
        if !book.owner_is_current(self.owner) || !invalidates(self.destination.as_str(), message) {
            return Ok(None);
        }
        if !book.signal(self.owner, Update::Unavailable(Domain::Bluetooth))? {
            return Ok(None);
        }
        book.begin_read(self.owner)
    }
}
fn invalidates(destination: &str, message: &Message) -> bool {
    let h = message.header();
    if h.message_type() != Type::Signal || !h.sender().is_some_and(|n| n.as_str() == destination) {
        return false;
    }
    let (Some(interface), Some(member), Some(path)) = (h.interface(), h.member(), h.path()) else {
        return false;
    };
    let body = message.body();
    match (interface.as_str(), member.as_str()) {
        (OBJECT_MANAGER, "InterfacesAdded") if path.as_str() == ROOT => {
            if body.len() > MAX_SIGNAL_BYTES {
                return true;
            }
            match body.deserialize::<(OwnedObjectPath, Interfaces)>() {
                Ok((p, i)) if bounded_text(p.as_str(), MAX_PATH_BYTES) && map_shape(&i).is_ok() => {
                    i.keys().any(|k| relevant(k))
                }
                _ => true,
            }
        }
        (OBJECT_MANAGER, "InterfacesRemoved") if path.as_str() == ROOT => {
            if body.len() > MAX_SIGNAL_BYTES {
                return true;
            }
            match body.deserialize::<(OwnedObjectPath, Vec<String>)>() {
                Ok((p, i))
                    if bounded_text(p.as_str(), MAX_PATH_BYTES)
                        && i.len() <= MAX_INTERFACES
                        && i.iter().all(|s| bounded_text(s, MAX_MEMBER_BYTES)) =>
                {
                    i.iter().any(|k| relevant(k))
                }
                _ => true,
            }
        }
        (PROPERTIES, "PropertiesChanged") if bluez_path(path.as_str()) => {
            if body.len() > MAX_SIGNAL_BYTES {
                return true;
            }
            match body.deserialize::<(String, Properties, Vec<String>)>() {
                Ok((i, p, invalid))
                    if bounded_text(&i, MAX_MEMBER_BYTES)
                        && p.len() <= MAX_PROPERTIES
                        && invalid.len() <= MAX_PROPERTIES
                        && p.keys()
                            .chain(&invalid)
                            .all(|k| bounded_text(k, MAX_MEMBER_BYTES)) =>
                {
                    relevant(&i)
                }
                _ => true,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;
    const A: &str = "/org/bluez/hci0";
    const B: &str = "/org/bluez/hci1";
    const P1: &str = "/org/bluez/hci0/dev_01";
    const P2: &str = "/org/bluez/hci0/dev_02";
    const P3: &str = "/org/bluez/hci1/dev_03";
    fn path(p: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(p.to_owned()).unwrap()
    }
    fn string(s: &str) -> OwnedValue {
        OwnedValue::try_from(Value::from(s.to_owned())).unwrap()
    }
    fn adapter(powered: bool) -> Interfaces {
        BTreeMap::from([(
            ADAPTER.into(),
            BTreeMap::from([("Powered".into(), powered.into())]),
        )])
    }
    fn device(
        adapter: &str,
        paired: bool,
        connected: bool,
        alias: &str,
        name: &str,
        address: &str,
    ) -> Interfaces {
        BTreeMap::from([(
            DEVICE.into(),
            BTreeMap::from([
                (
                    "Adapter".into(),
                    OwnedValue::try_from(Value::from(path(adapter))).unwrap(),
                ),
                ("Paired".into(), paired.into()),
                ("Connected".into(), connected.into()),
                ("Alias".into(), string(alias)),
                ("Name".into(), string(name)),
                ("Address".into(), string(address)),
                ("Icon".into(), string("audio-headset")),
            ]),
        )])
    }
    fn snapshot() -> ManagedObjects {
        let mut paired = device(A, true, true, "Zulu", "ignored", "00:11:22:33:44:01");
        paired.insert(
            BATTERY.into(),
            BTreeMap::from([("Percentage".into(), 80u8.into())]),
        );
        let mut second = device(A, true, false, "", "Alpha", "00:11:22:33:44:02");
        second
            .get_mut(DEVICE)
            .unwrap()
            .insert("Icon".into(), string("/never/open.svg"));
        let mut orphan = device(
            "/org/bluez/hci9",
            true,
            true,
            "orphan",
            "ignored",
            "ignored",
        );
        orphan
            .get_mut(DEVICE)
            .unwrap()
            .insert("Name".into(), 9u32.into());
        ManagedObjects::from([
            (path(A), adapter(true)),
            (path(B), adapter(false)),
            (path(P1), paired),
            (path(P2), second),
            (
                path(P3),
                device(B, true, false, "", "", "00:11:22:33:44:03"),
            ),
            (
                path("/org/bluez/hci0/dev_04"),
                device(
                    A,
                    false,
                    true,
                    &"x".repeat(MAX_TEXT_BYTES + 1),
                    "unpaired",
                    "unpaired",
                ),
            ),
            (path("/org/bluez/hci9/dev_05"), orphan),
        ])
    }
    #[test]
    fn source_paired_visible_current_adapter_names_battery_and_locale_order() {
        let mut s = project(snapshot()).unwrap();
        assert!(s.available && s.enabled && s.read_only);
        assert_eq!(
            s.devices
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["Zulu", "00:11:22:33:44:03", "Alpha"]
        );
        assert_eq!(s.devices[0].battery_percentage, 80);
        assert!(s.devices[0].connected);
        assert_eq!(s.devices[2].icon, "bluetooth");
        assert_eq!(s.devices[2].battery_percentage, -1);
        assert!(s.devices.iter().all(|d| !d.busy));
        sort_devices(&mut s.devices, Some(&|a, b| b.cmp(a)));
        assert_eq!(
            s.devices
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["Zulu", "Alpha", "00:11:22:33:44:03"]
        );
        assert!(
            project(ManagedObjects::new())
                .is_ok_and(|s| !s.available && !s.enabled && s.read_only && s.devices.is_empty())
        );
    }
    #[test]
    fn required_values_and_caps_fail_closed_not_empty_or_off() {
        let mut m = snapshot();
        m.get_mut(&path(A))
            .unwrap()
            .get_mut(ADAPTER)
            .unwrap()
            .insert("Powered".into(), 0u32.into());
        assert_eq!(project(m), Err(ReadFailure::Malformed));
        let mut m = snapshot();
        m.get_mut(&path(P1))
            .unwrap()
            .get_mut(BATTERY)
            .unwrap()
            .insert("Percentage".into(), 101u8.into());
        assert_eq!(project(m), Err(ReadFailure::Malformed));
        let mut m = snapshot();
        m.get_mut(&path(P1))
            .unwrap()
            .get_mut(DEVICE)
            .unwrap()
            .remove("Connected");
        assert_eq!(project(m), Err(ReadFailure::Malformed));
        let mut m = ManagedObjects::new();
        for i in 0..=MAX_OBJECTS {
            m.insert(path(&format!("/org/bluez/x{i}")), Interfaces::new());
        }
        assert_eq!(project(m), Err(ReadFailure::Limit));
        let mut m = snapshot();
        let props = m.get_mut(&path(P1)).unwrap().get_mut(DEVICE).unwrap();
        for i in 0..MAX_PROPERTIES {
            props.insert(format!("extra{i}"), 0u8.into());
        }
        assert_eq!(project(m), Err(ReadFailure::Limit));
        let mut m = snapshot();
        for i in 0..MAX_ROWS {
            m.insert(
                path(&format!("/org/bluez/hci0/dev_extra{i}")),
                device(A, true, false, "x", "", ""),
            );
        }
        assert_eq!(project(m), Err(ReadFailure::Limit));
        let mut m = ManagedObjects::from([(path(A), adapter(true))]);
        for i in 0..MAX_ROWS {
            m.insert(
                path(&format!("/org/bluez/hci0/dev_long{i}")),
                device(A, true, false, &"a".repeat(MAX_TEXT_BYTES), "", ""),
            );
        }
        assert_eq!(project(m), Err(ReadFailure::Limit)); // aggregate text budget
        let mut m = snapshot();
        let interfaces = m.get_mut(&path(A)).unwrap();
        for i in 0..MAX_INTERFACES {
            interfaces.insert(format!("org.bluez.extra{i}"), Properties::new());
        }
        assert_eq!(project(m), Err(ReadFailure::Limit));
        let msg = Message::signal(ROOT, OBJECT_MANAGER, "Fixture")
            .unwrap()
            .build(&(0u32,))
            .unwrap();
        assert_eq!(
            decode_reply(&msg),
            ReadStatus::Unknown(ReadFailure::Malformed)
        );
        let mut m = snapshot();
        m.get_mut(&path(A))
            .unwrap()
            .get_mut(ADAPTER)
            .unwrap()
            .insert(
                "extra".into(),
                OwnedValue::try_from(Value::from(vec![0u8; MAX_REPLY_BYTES])).unwrap(),
            );
        let oversized = Message::signal(ROOT, OBJECT_MANAGER, "Fixture")
            .unwrap()
            .build(&m)
            .unwrap();
        assert_eq!(
            decode_reply(&oversized),
            ReadStatus::Unknown(ReadFailure::Limit)
        );
    }
    #[test]
    fn exact_signal_sender_path_member_and_interface_invalidate_only_relevant() {
        let signal = |sender: &str, p: &str, iface: &str, member: &str, value: &str| {
            Message::signal(p, iface, member)
                .unwrap()
                .sender(sender.to_owned())
                .unwrap()
                .build(&(value, Properties::new(), Vec::<String>::new()))
                .unwrap()
        };
        assert!(invalidates(
            ":1.70",
            &signal(":1.70", P1, PROPERTIES, "PropertiesChanged", BATTERY)
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.99", P1, PROPERTIES, "PropertiesChanged", BATTERY)
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(
                ":1.70",
                "/unrelated",
                PROPERTIES,
                "PropertiesChanged",
                BATTERY
            )
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.70", P1, PROPERTIES, "Other", BATTERY)
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(
                ":1.70",
                P1,
                PROPERTIES,
                "PropertiesChanged",
                "org.bluez.GattCharacteristic1"
            )
        ));
        let add = Message::signal(ROOT, OBJECT_MANAGER, "InterfacesAdded")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&(path(P1), device(A, true, false, "paired", "", "")))
            .unwrap();
        assert!(invalidates(":1.70", &add));
        let remove = Message::signal(ROOT, OBJECT_MANAGER, "InterfacesRemoved")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&(path(P1), vec![DEVICE]))
            .unwrap();
        assert!(invalidates(":1.70", &remove));
        let bad = Message::signal(P1, PROPERTIES, "PropertiesChanged")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&())
            .unwrap();
        assert!(invalidates(":1.70", &bad));
        let unrelated = Message::signal(ROOT, OBJECT_MANAGER, "InterfacesAdded")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&(
                path(P1),
                BTreeMap::from([("org.bluez.GattCharacteristic1", Properties::new())]),
            ))
            .unwrap();
        assert!(!invalidates(":1.70", &unrelated));
    }
    #[test]
    fn stale_receipt_cannot_publish_or_call_host_comparator() {
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let owner = book
            .bind_owner(session, Domain::Bluetooth)
            .unwrap()
            .unwrap();
        let ticket = book.begin_read(owner).unwrap().unwrap();
        let stale = BluetoothReadResult {
            ticket,
            status: ReadStatus::Decoded(project(snapshot()).unwrap()),
        };
        let current = book.begin_read(owner).unwrap().unwrap();
        assert!(
            !stale
                .finish_with_order(&mut book, Some(&|_, _| panic!("stale locale callback")))
                .unwrap()
        );
        assert!(book.snapshot().unwrap().bluetooth.is_none());
        let result = BluetoothReadResult {
            ticket: current,
            status: ReadStatus::Decoded(project(snapshot()).unwrap()),
        };
        assert!(
            result
                .finish_with_order(&mut book, Some(&|a, b| b.cmp(a)))
                .unwrap()
        );
        assert_eq!(
            book.snapshot().unwrap().bluetooth.as_ref().unwrap().devices[1].name,
            "Alpha"
        );
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
        };
        struct Manager {
            reads: Arc<AtomicUsize>,
            block: Arc<AtomicBool>,
            entered: async_channel::Sender<()>,
            release: async_channel::Receiver<()>,
        }
        #[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
        impl Manager {
            #[zbus(name = "GetManagedObjects")]
            async fn get_managed_objects(&self) -> ManagedObjects {
                self.reads.fetch_add(1, Ordering::Relaxed);
                if self.block.load(Ordering::Relaxed) {
                    self.entered.send(()).await.unwrap();
                    let _ = self.release.recv().await;
                }
                snapshot()
            }
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn actual_source_snapshot_signal_stale_owner_and_pending_read_revocation() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let reads = Arc::new(AtomicUsize::new(0));
                let block = Arc::new(AtomicBool::new(false));
                let (entered_tx, entered) = async_channel::bounded(1);
                let (release, release_rx) = async_channel::bounded(1);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        ROOT,
                        Manager {
                            reads: reads.clone(),
                            block: block.clone(),
                            entered: entered_tx,
                            release: release_rx,
                        },
                    )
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
                assert!(!server.is_closed());
                let mut book = ObservationBook::default();
                let session = book.begin_session().unwrap();
                let owner = book
                    .bind_owner(session, Domain::Bluetooth)
                    .unwrap()
                    .unwrap();
                assert!(
                    BluetoothBinding::from_verified_owner(
                        &client,
                        &book,
                        owner,
                        Bus::Session,
                        SERVICE,
                        ":1.70"
                    )
                    .is_err()
                );
                assert!(
                    BluetoothBinding::from_verified_owner(
                        &client,
                        &book,
                        owner,
                        Bus::System,
                        SERVICE,
                        SERVICE
                    )
                    .is_err()
                );
                let binding = BluetoothBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::System,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let read = binding.prepare_read(&mut book, ticket).unwrap();
                assert!(binding.prepare_read(&mut book, ticket).is_err());
                let result = binding.read(read, std::future::pending()).await.unwrap();
                assert!(book.snapshot().unwrap().bluetooth.is_none());
                assert!(result.finish(&mut book).unwrap());
                assert_eq!(
                    book.snapshot()
                        .unwrap()
                        .bluetooth
                        .as_ref()
                        .unwrap()
                        .devices
                        .len(),
                    3
                );
                assert_eq!(reads.load(Ordering::Relaxed), 1);
                let wrong = Message::signal(P1, PROPERTIES, "PropertiesChanged")
                    .unwrap()
                    .sender(":1.99")
                    .unwrap()
                    .build(&(DEVICE, Properties::new(), Vec::<String>::new()))
                    .unwrap();
                assert!(binding.changed(&mut book, &wrong).unwrap().is_none());
                assert!(book.snapshot().unwrap().bluetooth.is_some());
                let signal = Message::signal(P1, PROPERTIES, "PropertiesChanged")
                    .unwrap()
                    .sender(":1.70")
                    .unwrap()
                    .build(&(
                        DEVICE,
                        BTreeMap::from([("Connected", OwnedValue::from(false))]),
                        Vec::<String>::new(),
                    ))
                    .unwrap();
                let ticket = binding.changed(&mut book, &signal).unwrap().unwrap();
                assert!(book.snapshot().unwrap().bluetooth.is_none()); // never trust payload
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                let expiry = binding.read(prep, std::future::ready(())).await.unwrap();
                assert_eq!(*expiry.status(), ReadStatus::Unknown(ReadFailure::Deadline));
                assert!(expiry.finish(&mut book).unwrap());
                assert_eq!(reads.load(Ordering::Relaxed), 1);
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                // Synthetic same unique name rebinding tests local owner ABA
                // without making a real system-bus owner claim.
                let second = book
                    .bind_owner(session, Domain::Bluetooth)
                    .unwrap()
                    .unwrap();
                let stale = binding.read(prep, std::future::pending()).await.unwrap();
                assert_eq!(*stale.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(!stale.finish(&mut book).unwrap());
                assert!(binding.changed(&mut book, &signal).unwrap().is_none());
                assert_eq!(reads.load(Ordering::Relaxed), 1);

                let binding = BluetoothBinding::from_verified_owner(
                    &client,
                    &book,
                    second,
                    Bus::System,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(second).unwrap().unwrap();
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                block.store(true, Ordering::Relaxed);
                let (result, ()) =
                    futures_lite::future::zip(binding.read(prep, std::future::pending()), async {
                        entered.recv().await.unwrap();
                        assert!(book.revoke_session(session));
                    })
                    .await;
                let result = result.unwrap();
                assert_eq!(*result.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(!result.finish(&mut book).unwrap());
                assert!(book.snapshot().is_none());
                release.send(()).await.unwrap(); // old remote call may finish
                assert_eq!(reads.load(Ordering::Relaxed), 2);
            });
        }
    }
}
