# Control Center service ownership

Source contracts: Lawn Compositor `3b2dad0c87e13a240acd3f4da1e8bd651538a321`,
`src/shell/controlcenter/session_services.rs` (`SessionClients`) and
`src/shell/menubar/wireless_status.rs` (`WirelessClient`, `WirelessHandler`).
The corresponding Cutefish SessionServices at `b9331feaf41b332672d4f0d4302056552a5a8323`
uses the existing framework's paired-device model, network monitor and shared audio backend.

[Lawn Framework at 163eb81c3984c151a5fc17383f49eed56ea42f8c](https://github.com/os-medusa/lawn-framework/tree/163eb81c3984c151a5fc17383f49eed56ea42f8c)
contains headless `lawn-clients`. It is the existing system-service client
implementation, not a new compositor API. Its constructors support supplied
Toolkit connections; the Toolkit `base::dbus::Connection::from_native`
wraps an existing zbus connection. Do not create a convenience system/session
connection or a second independent owner per domain. The foreground host must
bind actual owner changes, current session admission and ordered observations.

## Bluetooth: passive adapter

The detached adapter uses the existing passed system connection and verified
unique `org.bluez` owner. The exact current Framework source is
`clients/bluez/mod.rs:30–32, 227–250, 351–420` and
`clients/bluez/object.rs:52–113, 256–281`.

- `/`, `org.freedesktop.DBus.ObjectManager.GetManagedObjects()` returns
  `a{oa{sa{sv}}}`. A current Adapter1 makes Bluetooth available; any adapter
  with Powered true makes it enabled. Device1.Adapter/Paired/Connected select
  paired devices on current adapters.
  Display title follows Alias, Name, then paired-device Address fallback;
  Icon is a theme identifier, Battery1.Percentage is optional. Connected rows
  precede others; host supplies its locale comparison, with deterministic
  lexical fallback and stable path tie break.
- Only relevant authenticated InterfacesAdded/Removed at `/` and
  PropertiesChanged on BlueZ objects invalidate and requery; no signal body
  is treated as a new state. The shared host installs its owner-scoped matches
  before requesting reads and delivers them in arrival order. Exact read
  tickets and bounded cancellation prevent stale/locked receipts applying.
- Read-only. No pairing agent, discovery, rfkill, power, connect/disconnect,
  GATT requests, notification connection or write authority. Passive
  observations disable both tile/panel controls and device-row actions;
  the detail remains available for reading. Local framework "busy" is not a
  remote observed operation state.
- Raw reply 512 KiB, 512 objects, 32 interfaces/object, 128 properties/interface,
  4096 properties total, 128 displayed rows, bounded text/identity/aggregate
  projection. Signal payloads are limited to 64 KiB. Already-received body
  length is checked before dictionary decoding; this is not a transport
  allocation or duplicate-wire-key proof. Oversize/malformed required
  values are Unknown, not a false off/empty state. Unpaired objects are not
  projected or copied into visible rows; do not log or persist paired names,
  address fallback or internal object identities.

The existing `bluez::Manager::new(ev, injected_bus)` establishes its own
owner watcher on the caller's Lawn event loop; its pairing timer is initialized
but agent export/RegisterAgent/RequestDefaultAgent are gated by explicit
`set_agent_enabled(true)` (`clients/bluez/agent.rs:300–430`).
`Manager::shared` additionally opens rfkill and may open a session notification
connection on failure. For eventual full controls the shell must arrange one
live framework owner on its shared runtime, explicit agent lifecycle if
needed, and exact action receipts/current device incarnation. Do not run the
passive adapter and a separate interactive manager as duplicate active owners.

## NetworkManager: passive manager overview

The existing Framework adapter at the same pinned commit exposes the manager
service/path and unique owner (`clients/networkmanager/mod.rs:10–18,37–52,204–210`),
wireless switch properties (252–253) and owner-scoped invalidation
(`clients/networkmanager/monitor.rs:123,167–197`).
The official [manager D-Bus contract](https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.html),
[enum values](https://networkmanager.dev/docs/api/latest/nm-dbus-types.html) and
[D-Bus Properties interface](https://dbus.freedesktop.org/doc/dbus-specification.html#standard-interfaces-properties)
specify the targeted properties and signals.

- Only five leaf `org.freedesktop.DBus.Properties.Get(interface, property)` calls
  at `/org/freedesktop/NetworkManager` on its verified unique owner:
  WirelessEnabled (b), WirelessHardwareEnabled (b), State (u), Connectivity (u),
  PrimaryConnectionType (s). No GetAll/GetManagedObjects, GetSettings,
  GetPermissions, saved profiles, secrets, device/connection paths, SSID,
  addresses or active probes. Raw primary type is discarded after broad
  Wi-Fi/Ethernet/other/unreported mapping.
- The wireless hardware flag describes RF-kill state, not proof of an
  adapter. Connectivity is the daemon's last reported check, not a new or
  guaranteed Internet test. Unknown sentinels render unavailable; malformed
  or unsupported enum values and denied/missing replies fail the snapshot
  closed. No connection, carrier, device list, AP or hotspot state is inferred.
- Each received reply is limited to 512 bytes before variant decoding; raw
  type maximum 256 bytes. Only authenticated manager-root StateChanged and
  relevant PropertiesChanged cause a fresh read; PrimaryConnection changes
  invalidate the type without reading its object identity. Signal replies
  are limited to 16 KiB / 128 changed and 128 invalidated properties.
  The five sequential reads are not an atomic daemon snapshot: the shared
  host installs matches before the read, orders invalidations and retires
  the exact read ticket/cancellation before publishing a current result.
- Manager overview and the prior full actionable NetworkState are mutually
  exclusive in the same owner domain. A read-only Network card uses the
  existing slot and generic network-category icon; the detail shows
  manager facts without a switch, rows, settings/scan/activation actions.
  The trusted host calls `select_network_overview_route` with its exact
  current session and prior owner (or owner absence) even when NetworkManager
  is unavailable. This retires old network ownership and marks the passive
  route without IO. Before the first exact passive transport request, prior
  full rows and scan state are retired. Passive route provenance (no observed values) remains
  read-only unavailable through malformed/denied replies, owner loss and
  session reset. A recreated observation book cannot restore actions on an
  existing passive controller. Only a validated full NetworkState from the current trusted ObservationBook
  restores the legacy controls; unscoped raw snapshots cannot restore them.
  Unknown never-passive routes retain their
  existing behavior. No periodic host polling or connectivity-check method
  is introduced.

## Remaining framework integration (not compositor requirements)

- **NetworkManager:** Framework `clients/networkmanager/mod.rs` has a
  verified-owner `Client::new(injected_bus)` and exact
  `/org/freedesktop` ObjectManager snapshot. Its full snapshot also requests
  each profile's GetSettings and GetPermissions; the Monitor and NetworkModel
  already manage owner changes, AP rows and profile lifecycle
  (`clients/networkmanager/PORT.md`). Do not introduce another full
  network monitor or profile/secret read just for a panel icon. Host needs
  to select and bind a shared monitor/handler, expose ordered bounded
  network rows and exact current action ownership, and verify policy and
  explicit enterprise/secret interactions. No scan/activation is inferred.
- **Audio:** Framework `clients/audio/README.md` documents the optional
  `native-audio` PipeWire backend (libpipewire-0.3, libspa-0.2 and libclang
  development SDK). `Session::new(remote)`, Backend::readiness_fd(),
  dispatch(Duration::ZERO), retry_at() and authoritative default-node/sink
  models are the real interfaces. Integrate the same native loop descriptor
  into the existing host owner event loop, never read or close it directly;
  remove stale watches before reconnect, rotate exact node IDs and update
  from confirmed observations. There is no established audio D-Bus setter
  to substitute for this backend. No second PulseAudio/PipeWire client,
  device process or default-node inference.
- Full service installation/policy, device acceptance and native event-loop
  integration remain unverified. The passive fixtures exercise only real
  in-process private zbus peers with synthetic data; they contact no
  desktop/system services.
