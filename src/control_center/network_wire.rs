// SPDX-License-Identifier: GPL-3.0-only
//! Read-only NetworkManager manager overview, not a profile/device model.
//! Source: lawn-framework 163eb81c3984c151a5fc17383f49eed56ea42f8c
//! clients/networkmanager/{mod,monitor}.rs and official NM manager/types API.
//! Exact five Properties.Get leaf reads on one verified unique system-bus
//! owner. No GetAll, ObjectManager, settings/profiles/permissions, SSID or
//! addresses, scan, activation, connectivity probe, separate connection.
use super::{
    adapters::Bus,
    observations::{BookError, Domain, ObservationBook, OwnerPin, ReadLease, ReadTicket, Update},
    state::{ManagerConnectivity, ManagerState, NetworkOverview, PrimaryKind},
    wire_client::SubmitError,
};
use std::{collections::HashMap, future::Future};
use zbus::{Connection, Message, message::Type, names::OwnedUniqueName, zvariant::OwnedValue};

pub const SERVICE: &str = "org.freedesktop.NetworkManager";
pub const PATH: &str = "/org/freedesktop/NetworkManager";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const READ_DEADLINE_MS: u64 = 25_000;
const MAX_REPLY_BYTES: usize = 512;
const MAX_TYPE_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 255;
const MAX_SIGNAL_BYTES: usize = 16 * 1024;
const MAX_SIGNAL_PROPERTIES: usize = 128;
type Properties = HashMap<String, OwnedValue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaf {
    WirelessEnabled,
    WirelessHardwareEnabled,
    State,
    Connectivity,
    PrimaryConnectionType,
}
impl Leaf {
    const ALL: [Self; 5] = [
        Self::WirelessEnabled,
        Self::WirelessHardwareEnabled,
        Self::State,
        Self::Connectivity,
        Self::PrimaryConnectionType,
    ];
    fn key(self) -> &'static str {
        match self {
            Self::WirelessEnabled => "WirelessEnabled",
            Self::WirelessHardwareEnabled => "WirelessHardwareEnabled",
            Self::State => "State",
            Self::Connectivity => "Connectivity",
            Self::PrimaryConnectionType => "PrimaryConnectionType",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Malformed,
    Limit,
    Transport,
    Deadline,
    Revoked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Decoded(NetworkOverview),
    Unknown(ReadFailure),
}
pub struct OverviewRead(ReadLease);
pub struct OverviewReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
}
impl OverviewReadResult {
    /// Not current UI state until the exact read ticket is accepted.
    pub fn status(&self) -> ReadStatus {
        self.status
    }
    pub fn finish(self, book: &mut ObservationBook) -> Result<bool, BookError> {
        book.finish_read(
            self.ticket,
            match self.status {
                ReadStatus::Decoded(v) => Update::NetworkOverview(v),
                ReadStatus::Unknown(_) => Update::NetworkOverviewUnavailable,
            },
        )
    }
}
fn manager_state(value: OwnedValue) -> Result<ManagerState, ReadFailure> {
    match u32::try_from(value).map_err(|_| ReadFailure::Malformed)? {
        0 => Ok(ManagerState::Unknown),
        10 => Ok(ManagerState::Disabled),
        20 => Ok(ManagerState::Disconnected),
        30 => Ok(ManagerState::Disconnecting),
        40 => Ok(ManagerState::Connecting),
        50 => Ok(ManagerState::Local),
        60 => Ok(ManagerState::Site),
        70 => Ok(ManagerState::Global),
        _ => Err(ReadFailure::Malformed),
    }
}
fn connectivity(value: OwnedValue) -> Result<ManagerConnectivity, ReadFailure> {
    match u32::try_from(value).map_err(|_| ReadFailure::Malformed)? {
        0 => Ok(ManagerConnectivity::Unknown),
        1 => Ok(ManagerConnectivity::None),
        2 => Ok(ManagerConnectivity::Portal),
        3 => Ok(ManagerConnectivity::Limited),
        4 => Ok(ManagerConnectivity::Full),
        _ => Err(ReadFailure::Malformed),
    }
}
fn primary_kind(value: OwnedValue) -> Result<PrimaryKind, ReadFailure> {
    let value = <&str>::try_from(&value).map_err(|_| ReadFailure::Malformed)?;
    if value.len() > MAX_TYPE_BYTES || value.contains('\0') {
        return Err(ReadFailure::Limit);
    }
    // Only source-known broad route classes, not profile IDs or actual
    // adapter presence. Discard the raw string; never display an unknown one.
    Ok(match value {
        "" => PrimaryKind::Unreported,
        "802-11-wireless" => PrimaryKind::Wifi,
        "802-3-ethernet" => PrimaryKind::Ethernet,
        _ => PrimaryKind::Other,
    })
}
fn bool_leaf(value: OwnedValue) -> Result<bool, ReadFailure> {
    bool::try_from(value).map_err(|_| ReadFailure::Malformed)
}
fn decode_leaf(message: &Message) -> Result<OwnedValue, ReadFailure> {
    let body = message.body();
    // Bound received bytes before decoding any variant; no transport
    // preallocation or wire duplicate-key guarantees are implied.
    if body.len() > MAX_REPLY_BYTES {
        return Err(ReadFailure::Limit);
    }
    body.deserialize::<OwnedValue>()
        .map_err(|_| ReadFailure::Malformed)
}

/// Host supplies the actual verified unique NetworkManager owner on the
/// same existing system connection, along with current local admission.
/// This local binding validates type/name shape, not service identity itself.
pub struct NetworkOverviewBinding<'a> {
    connection: &'a Connection,
    owner: OwnerPin,
    destination: OwnedUniqueName,
}
impl<'a> NetworkOverviewBinding<'a> {
    pub fn from_verified_owner(
        connection: &'a Connection,
        book: &ObservationBook,
        owner: OwnerPin,
        bus: Bus,
        service: &str,
        destination: &str,
    ) -> Result<Self, SubmitError> {
        if owner.domain() != Domain::Network
            || bus != Bus::System
            || service != SERVICE
            || destination.len() > MAX_NAME_BYTES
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
    ) -> Result<OverviewRead, SubmitError> {
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        book.start_passive_network_read(ticket)
            .map(OverviewRead)
            .ok_or(SubmitError::Stale)
    }
    async fn leaf(&self, lease: &ReadLease, field: Leaf) -> Result<OwnedValue, ReadFailure> {
        if !lease.is_current() {
            return Err(ReadFailure::Revoked);
        }
        let reply = self
            .connection
            .call_method(
                Some(self.destination.as_str()),
                PATH,
                Some(PROPERTIES),
                "Get",
                &(SERVICE, field.key()),
            )
            .await
            .map_err(|_| ReadFailure::Transport)?;
        decode_leaf(&reply)
    }
    async fn read_overview(&self, lease: &ReadLease) -> Result<NetworkOverview, ReadFailure> {
        // Only these fields are fetched, each decoded immediately. Ordered
        // host signals retire the entire exact read between any two calls.
        // Sequential property reads are not an atomic daemon transaction.
        Ok(NetworkOverview {
            wireless_enabled: bool_leaf(self.leaf(lease, Leaf::WirelessEnabled).await?)?,
            wireless_hardware_enabled: bool_leaf(
                self.leaf(lease, Leaf::WirelessHardwareEnabled).await?,
            )?,
            state: manager_state(self.leaf(lease, Leaf::State).await?)?,
            last_connectivity: connectivity(self.leaf(lease, Leaf::Connectivity).await?)?,
            primary_kind: primary_kind(self.leaf(lease, Leaf::PrimaryConnectionType).await?)?,
        })
    }
    pub async fn read(
        &self,
        read: OverviewRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<OverviewReadResult, SubmitError> {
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
                        match self.read_overview(&lease).await {
                            Ok(v) => ReadStatus::Decoded(v),
                            Err(e) => ReadStatus::Unknown(e),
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
        Ok(OverviewReadResult { ticket, status })
    }
    /// Existing shared host installs exact owner-scoped signal watches
    /// before reading; only arrival-ordered invalidation, no signal values
    /// become state. Caller schedules/coalesces a current requery; no polling.
    pub fn changed(
        &self,
        book: &mut ObservationBook,
        message: &Message,
    ) -> Result<Option<ReadTicket>, BookError> {
        if !book.owner_is_current(self.owner) || !invalidates(self.destination.as_str(), message) {
            return Ok(None);
        }
        if !book.signal(self.owner, Update::NetworkOverviewUnavailable)? {
            return Ok(None);
        }
        book.begin_read(self.owner)
    }
}
fn invalidates(destination: &str, message: &Message) -> bool {
    let h = message.header();
    if h.message_type() != Type::Signal
        || h.path().is_none_or(|p| p.as_str() != PATH)
        || !h.sender().is_some_and(|n| n.as_str() == destination)
    {
        return false;
    }
    let (Some(iface), Some(member)) = (h.interface(), h.member()) else {
        return false;
    };
    match (iface.as_str(), member.as_str()) {
        (SERVICE, "StateChanged") => true,
        (PROPERTIES, "PropertiesChanged") => {
            let body = message.body();
            if body.len() > MAX_SIGNAL_BYTES {
                return true;
            }
            match body.deserialize::<(String, Properties, Vec<String>)>() {
                Ok((i, changed, invalid))
                    if i.len() <= MAX_NAME_BYTES
                        && changed.len() <= MAX_SIGNAL_PROPERTIES
                        && invalid.len() <= MAX_SIGNAL_PROPERTIES
                        && changed
                            .keys()
                            .chain(&invalid)
                            .all(|k| k.len() <= MAX_NAME_BYTES) =>
                {
                    i == SERVICE
                        && changed.keys().chain(&invalid).any(|key| {
                            key == "PrimaryConnection"
                                || Leaf::ALL.iter().any(|field| field.key() == key)
                        })
                }
                _ => true, // malformed authenticated root envelope: requery
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;
    fn string(s: &str) -> OwnedValue {
        OwnedValue::try_from(Value::from(s.to_owned())).unwrap()
    }
    #[test]
    fn exact_enum_and_broad_type_no_unknown_numeric_or_raw_name_display() {
        for (n, v) in [
            (0, ManagerState::Unknown),
            (10, ManagerState::Disabled),
            (20, ManagerState::Disconnected),
            (30, ManagerState::Disconnecting),
            (40, ManagerState::Connecting),
            (50, ManagerState::Local),
            (60, ManagerState::Site),
            (70, ManagerState::Global),
        ] {
            assert_eq!(manager_state(OwnedValue::from(n as u32)), Ok(v));
        }
        assert_eq!(manager_state(71u32.into()), Err(ReadFailure::Malformed));
        assert_eq!(manager_state(string("70")), Err(ReadFailure::Malformed));
        for (n, v) in [
            (0, ManagerConnectivity::Unknown),
            (1, ManagerConnectivity::None),
            (2, ManagerConnectivity::Portal),
            (3, ManagerConnectivity::Limited),
            (4, ManagerConnectivity::Full),
        ] {
            assert_eq!(connectivity(OwnedValue::from(n as u32)), Ok(v));
        }
        assert_eq!(connectivity(5u32.into()), Err(ReadFailure::Malformed));
        assert_eq!(bool_leaf(true.into()), Ok(true));
        assert_eq!(bool_leaf(1u32.into()), Err(ReadFailure::Malformed));
        for (s, v) in [
            ("", PrimaryKind::Unreported),
            ("802-11-wireless", PrimaryKind::Wifi),
            ("802-3-ethernet", PrimaryKind::Ethernet),
            ("untrusted arbitrary name", PrimaryKind::Other),
        ] {
            assert_eq!(primary_kind(string(s)), Ok(v));
        }
        assert_eq!(
            primary_kind(string(&"x".repeat(MAX_TYPE_BYTES + 1))),
            Err(ReadFailure::Limit)
        );
    }
    #[test]
    fn bounded_variant_get_reply_before_decoding_and_exact_variant_type() {
        let response = |v: OwnedValue| {
            Message::signal(PATH, PROPERTIES, "Fixture")
                .unwrap()
                .build(&v)
                .unwrap()
        };
        assert_eq!(
            bool_leaf(decode_leaf(&response(true.into())).unwrap()),
            Ok(true)
        );
        let bad = Message::signal(PATH, PROPERTIES, "Fixture")
            .unwrap()
            .build(&true)
            .unwrap();
        assert!(matches!(decode_leaf(&bad), Err(ReadFailure::Malformed)));
        let oversize = response(string(&"x".repeat(MAX_REPLY_BYTES + 1)));
        assert!(matches!(decode_leaf(&oversize), Err(ReadFailure::Limit)));
    }
    #[test]
    fn source_signal_headers_and_relevant_keys_only_invalidate() {
        let signal = |sender: &str, object: &str, iface: &str, key: &str| {
            Message::signal(object, PROPERTIES, "PropertiesChanged")
                .unwrap()
                .sender(sender.to_owned())
                .unwrap()
                .build(&(
                    iface,
                    HashMap::from([(key, OwnedValue::from(true))]),
                    Vec::<String>::new(),
                ))
                .unwrap()
        };
        assert!(invalidates(
            ":1.70",
            &signal(":1.70", PATH, SERVICE, "Connectivity")
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.99", PATH, SERVICE, "Connectivity")
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(
                ":1.70",
                "/org/freedesktop/NetworkManager/Devices/1",
                SERVICE,
                "State"
            )
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.70", PATH, "org.example.Interface", "State")
        ));
        assert!(invalidates(
            ":1.70",
            &signal(":1.70", PATH, SERVICE, "PrimaryConnection")
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.70", PATH, SERVICE, "Devices")
        ));
        assert!(!invalidates(
            ":1.70",
            &signal(":1.70", PATH, SERVICE, "GlobalDnsConfiguration")
        ));
        let invalid = Message::signal(PATH, PROPERTIES, "PropertiesChanged")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&(SERVICE, Properties::new(), vec!["PrimaryConnectionType"]))
            .unwrap();
        assert!(invalidates(":1.70", &invalid));
        let state = Message::signal(PATH, SERVICE, "StateChanged")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&20u32)
            .unwrap();
        assert!(invalidates(":1.70", &state));
        let malformed = Message::signal(PATH, PROPERTIES, "PropertiesChanged")
            .unwrap()
            .sender(":1.70")
            .unwrap()
            .build(&())
            .unwrap();
        assert!(invalidates(":1.70", &malformed));
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
        };
        struct Manager {
            called: Arc<Mutex<Vec<&'static str>>>,
            block: Arc<AtomicBool>,
            entered: async_channel::Sender<()>,
            release: async_channel::Receiver<()>,
        }
        impl Manager {
            fn note(&self, name: &'static str) {
                self.called.lock().unwrap().push(name);
            }
        }
        #[zbus::interface(name = "org.freedesktop.NetworkManager")]
        impl Manager {
            #[zbus(property, name = "WirelessEnabled")]
            fn wireless_enabled(&self) -> bool {
                self.note("WirelessEnabled");
                true
            }
            #[zbus(property, name = "WirelessHardwareEnabled")]
            async fn wireless_hardware_enabled(&self) -> bool {
                self.note("WirelessHardwareEnabled");
                if self.block.load(Ordering::Relaxed) {
                    self.entered.send(()).await.unwrap();
                    let _ = self.release.recv().await;
                }
                true
            }
            #[zbus(property, name = "State")]
            fn state(&self) -> u32 {
                self.note("State");
                70
            }
            #[zbus(property, name = "Connectivity")]
            fn connectivity(&self) -> u32 {
                self.note("Connectivity");
                3
            }
            #[zbus(property, name = "PrimaryConnectionType")]
            fn primary_connection_type(&self) -> String {
                self.note("PrimaryConnectionType");
                "802-3-ethernet".into()
            }
            #[zbus(property, name = "GlobalDnsConfiguration")]
            fn forbidden_extra(&self) -> String {
                self.note("Forbidden");
                "do not read".into()
            }
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn actual_five_get_only_source_projection_signal_owner_aba_and_pending_revocation() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let called = Arc::new(Mutex::new(Vec::new()));
                let block = Arc::new(AtomicBool::new(false));
                let (entered_tx, entered) = async_channel::bounded(1);
                let (release, release_rx) = async_channel::bounded(1);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(
                        PATH,
                        Manager {
                            called: called.clone(),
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
                let owner = book.bind_owner(session, Domain::Network).unwrap().unwrap();
                assert!(
                    NetworkOverviewBinding::from_verified_owner(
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
                    NetworkOverviewBinding::from_verified_owner(
                        &client,
                        &book,
                        owner,
                        Bus::System,
                        SERVICE,
                        SERVICE
                    )
                    .is_err()
                );
                let binding = NetworkOverviewBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::System,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                book.signal(
                    owner,
                    Update::Network(super::super::super::state::NetworkState::default()),
                )
                .unwrap();
                assert!(book.snapshot().unwrap().network.is_some());
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                assert!(binding.prepare_read(&mut book, ticket).is_err());
                assert!(book.snapshot().unwrap().network_is_passive());
                assert!(book.snapshot().unwrap().network.is_none());
                assert!(book.snapshot().unwrap().network_overview.is_none());
                assert!(called.lock().unwrap().is_empty());
                let result = binding.read(prep, std::future::pending()).await.unwrap();
                assert_eq!(
                    result.status(),
                    ReadStatus::Decoded(NetworkOverview {
                        state: ManagerState::Global,
                        last_connectivity: ManagerConnectivity::Limited,
                        wireless_hardware_enabled: true,
                        wireless_enabled: true,
                        primary_kind: PrimaryKind::Ethernet
                    })
                );
                assert!(book.snapshot().unwrap().network_overview.is_none());
                assert!(result.finish(&mut book).unwrap());
                assert!(book.snapshot().unwrap().network.is_none());
                assert_eq!(*called.lock().unwrap(), Leaf::ALL.map(Leaf::key));
                let wrong = Message::signal(PATH, SERVICE, "StateChanged")
                    .unwrap()
                    .sender(":1.99")
                    .unwrap()
                    .build(&20u32)
                    .unwrap();
                assert!(binding.changed(&mut book, &wrong).unwrap().is_none());
                assert!(book.snapshot().unwrap().network_overview.is_some());
                let signal = Message::signal(PATH, SERVICE, "StateChanged")
                    .unwrap()
                    .sender(":1.70")
                    .unwrap()
                    .build(&20u32)
                    .unwrap();
                let ticket = binding.changed(&mut book, &signal).unwrap().unwrap();
                assert!(book.snapshot().unwrap().network_overview.is_none());
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                let expired = binding.read(prep, std::future::ready(())).await.unwrap();
                assert_eq!(expired.status(), ReadStatus::Unknown(ReadFailure::Deadline));
                assert!(expired.finish(&mut book).unwrap());
                assert!(book.snapshot().unwrap().network_is_passive());
                assert!(book.snapshot().unwrap().network_overview.is_none());
                assert_eq!(called.lock().unwrap().len(), 5);

                let ticket = book.begin_read(owner).unwrap().unwrap();
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                let next = book.bind_owner(session, Domain::Network).unwrap().unwrap();
                let stale = binding.read(prep, std::future::pending()).await.unwrap();
                assert_eq!(stale.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(!stale.finish(&mut book).unwrap());
                assert!(binding.changed(&mut book, &signal).unwrap().is_none());
                assert_eq!(called.lock().unwrap().len(), 5);

                let binding = NetworkOverviewBinding::from_verified_owner(
                    &client,
                    &book,
                    next,
                    Bus::System,
                    SERVICE,
                    ":1.70",
                )
                .unwrap();
                let ticket = book.begin_read(next).unwrap().unwrap();
                let prep = binding.prepare_read(&mut book, ticket).unwrap();
                block.store(true, Ordering::Relaxed);
                let (result, ()) =
                    futures_lite::future::zip(binding.read(prep, std::future::pending()), async {
                        entered.recv().await.unwrap();
                        assert!(book.revoke_session(session));
                    })
                    .await;
                let result = result.unwrap();
                assert_eq!(result.status(), ReadStatus::Unknown(ReadFailure::Revoked));
                assert!(!result.finish(&mut book).unwrap());
                assert!(book.snapshot().is_none());
                release.send(()).await.unwrap();
                assert_eq!(
                    &called.lock().unwrap()[5..],
                    &["WirelessEnabled", "WirelessHardwareEnabled"]
                );
                let _fresh = book.begin_session().unwrap();
                assert!(book.snapshot().unwrap().network_is_passive());
                assert!(book.snapshot().unwrap().network_overview.is_none());
                // No remaining leaf, GetAll, profile/permission/SSID read,
                // or user network action was invoked.
            });
        }
    }
}
