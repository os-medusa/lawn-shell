// SPDX-License-Identifier: GPL-3.0-only
//! Shared screen/keyboard setters for the OSD's actual model-approved serial
//! batch lease, not an arbitrary integer setter. Source pinned compositor
//! menubar/brightness.rs: setValue(i32), UPower SetBrightness(i32), both
//! NoReplyExpected. The same OwnerBinding/KeyboardBinding used to obtain
//! confirmed level observations carries the exact caller-owned connection.
//! Native kernel-backlight dispatch instead uses Framework's typed ack-only
//! setter and its actual ordered readback, on the same existing serial
//! transport lease. No second service/connection/worker, no inference.
use super::{
    adapters::Bus,
    brightness_wire,
    keyboard_wire::{self, KeyboardBinding},
    observations::{Domain, ObservationBook, OwnerPin, OwnerRevision, WriteAttempt},
    state::KeyboardBrightnessState,
    wire_client::OwnerBinding,
};
#[cfg(feature = "native-backlight")]
use super::{
    brightness_native::{NativeScreenBinding, NativeWire},
    observations::NativeBrightnessStamp,
};
use crate::osd::{
    controller::{
        LevelAuthority, LevelBatchDispatch, LevelBatchReceipt, LevelLane, OsdController,
        OsdTransportLease, SubmitError,
    },
    model::{LevelChange, Levels},
};
#[cfg(feature = "native-backlight")]
use lawn_clients::brightness::{MAX_PERCENT, MIN_PERCENT};
use std::{future::Future, sync::Arc};
use zbus::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmedLevel {
    Screen(i32),
    #[cfg(feature = "native-backlight")]
    NativeScreen(i32, NativeBrightnessStamp),
    Keyboard(KeyboardBrightnessState),
}
/// Read-only, exact correspondence between the current OSD aggregate
/// observation and one settled per-domain shared service owner. It conveys
/// no permission to write: only the serial controller's nonclone dispatch
/// can trigger a setter. Host obtains actual current LevelAuthority from
/// its authenticated session/output/level owner, not by echoing old stamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsdLevelBindingStamp {
    authority: LevelAuthority,
    lane: LevelLane,
    owner: OwnerRevision,
    level: ConfirmedLevel,
}
impl ConfirmedLevel {
    fn from_book(book: &ObservationBook, domain: Domain) -> Option<Self> {
        let state = book.snapshot()?;
        match domain {
            Domain::Brightness => {
                let percent = state.brightness.filter(|v| v.enabled)?.percent;
                #[cfg(feature = "native-backlight")]
                {
                    let owner = book.owner_pin(Domain::Brightness)?;
                    if book.native_brightness_owner(owner) {
                        return Some(Self::NativeScreen(
                            percent,
                            NativeBrightnessStamp::from_revision(book.owner_revision(owner)?),
                        ));
                    }
                }
                Some(Self::Screen(percent))
            }
            Domain::KeyboardBrightness => state.keyboard.filter(|v| v.valid()).map(Self::Keyboard),
            _ => None,
        }
    }
    fn matches(self, levels: &Levels) -> bool {
        match self {
            Self::Screen(value) => {
                levels.brightness == Some(value) && levels.native_brightness.is_none()
            }
            #[cfg(feature = "native-backlight")]
            Self::NativeScreen(value, stamp) => {
                levels.brightness == Some(value) && levels.native_brightness == Some(stamp)
            }
            Self::Keyboard(level) => levels
                .keyboard
                .is_some_and(|v| v.value == level.value && v.maximum == level.maximum),
        }
    }
}
impl OsdLevelBindingStamp {
    fn mint(
        controller: &OsdController,
        book: &ObservationBook,
        owner: OwnerPin,
        current: Option<LevelAuthority>,
    ) -> Option<Self> {
        let authority = current?;
        if controller.is_stopped()
            || controller.model().level_authority() != Some((authority.admission, authority.stamp))
        {
            return None;
        }
        let lane = controller.transport_lane(current)?;
        if !book.osd_write_ready(owner, lane) {
            return None;
        }
        let stamp = book.owner_revision(owner)?;
        let level = ConfirmedLevel::from_book(book, owner.domain())?;
        level
            .matches(controller.model().confirmed_levels())
            .then_some(Self {
                authority,
                lane,
                owner: stamp,
                level,
            })
    }
    fn valid(
        self,
        controller: &OsdController,
        book: &ObservationBook,
        owner: OwnerPin,
        current: Option<LevelAuthority>,
        dispatch: &LevelBatchDispatch,
    ) -> bool {
        current == Some(self.authority)
            && dispatch.authority() == self.authority
            && dispatch.lane() == self.lane
            && controller.transport_lane(current) == Some(self.lane)
            && self.owner.owner() == owner
            && book.revision_current(self.owner)
            && book.osd_write_ready(owner, self.lane)
            && ConfirmedLevel::from_book(book, owner.domain()) == Some(self.level)
            && self.level.matches(controller.model().confirmed_levels())
            && controller.dispatch_current(dispatch, current)
    }
}
/// Nonclone prepared transport retains the exact dispatch until its
/// explicit completion. No live controller/book borrow is held across IO.
/// Cancellation of a borrowed run future leaves `abort` available; dropping
/// the entire wrapper reports a terminal failure to the controller mailbox.
#[must_use = "complete or abort the exact prepared OSD dispatch"]
pub struct PreparedOsdLevel<'a> {
    endpoint: Endpoint<'a>,
    value: i32,
    dispatch: Option<LevelBatchDispatch>,
    transport: Option<OsdTransportLease>,
    observation: Option<async_channel::Receiver<()>>,
    attempt: Arc<WriteAttempt>,
    started: bool,
}
impl PreparedOsdLevel<'_> {
    fn current(&self) -> bool {
        self.transport
            .as_ref()
            .is_some_and(OsdTransportLease::current)
            && self.observation.as_ref().is_some_and(|o| !o.is_closed())
    }
    fn failure(&self) -> SubmitError {
        if self.attempt.possible() {
            SubmitError::Unknown
        } else {
            SubmitError::Rejected
        }
    }
    fn before_send(&self) -> Result<(), SubmitError> {
        if !self.current() {
            return Err(self.failure());
        }
        if !self.attempt.mark_possible() {
            return Err(SubmitError::Unknown);
        }
        if !self.current() {
            return Err(self.failure());
        }
        Ok(())
    }
    async fn transmit(&self) -> Result<(), SubmitError> {
        match &self.endpoint {
            Endpoint::Legacy {
                connection,
                destination,
                path,
                interface,
                method,
            } => {
                if connection.is_closed() {
                    return Err(SubmitError::Rejected);
                }
                let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(connection)
                    .destination(*destination)
                    .map_err(|_| SubmitError::Rejected)?
                    .path(*path)
                    .map_err(|_| SubmitError::Rejected)?
                    .interface(*interface)
                    .map_err(|_| SubmitError::Rejected)?
                    .cache_properties(zbus::proxy::CacheProperties::No)
                    .build()
                    .await
                    .map_err(|_| SubmitError::Unknown)?;
                self.before_send()?;
                proxy
                    .call_noreply(*method, &(self.value,))
                    .await
                    .map_err(|_| SubmitError::Unknown)
            }
            #[cfg(feature = "native-backlight")]
            Endpoint::NativeScreen(wire) => {
                let value = u8::try_from(self.value).map_err(|_| SubmitError::Rejected)?;
                wire.submit(value, || self.before_send().is_ok())
                    .await
                    .map_err(|_| self.failure())
            }
        }
    }
    async fn await_result(&self, deadline: impl Future<Output = ()>) -> Result<(), SubmitError> {
        if !self.current() {
            return Err(self.failure());
        }
        let transport = self.transport.as_ref().ok_or(SubmitError::Rejected)?;
        let observation = self.observation.as_ref().ok_or(SubmitError::Rejected)?;
        let result = futures_lite::future::or(
            async {
                let _ = futures_lite::future::or(transport.revoked(), async {
                    let _ = observation.recv().await;
                })
                .await;
                Err(self.failure())
            },
            futures_lite::future::or(
                async {
                    deadline.await;
                    Err(self.failure())
                },
                self.transmit(),
            ),
        )
        .await;
        if self.current() {
            result
        } else {
            Err(self.failure())
        }
    }
    fn complete(&mut self, mut result: Result<(), SubmitError>) -> Option<LevelBatchReceipt> {
        let dispatch = self.dispatch.take()?;
        // Preserve success only after actual transport submission (legacy)
        // or method acknowledgment (native). Neither confirms hardware.
        // The observation book separately forbids native same-lane reuse
        // without a new exact actual readback.
        if result.is_ok() && (!self.current() || !self.attempt.mark_accepted()) {
            result = Err(self.failure());
        }
        drop(self.transport.take());
        drop(self.observation.take());
        Some(dispatch.complete(result))
    }
    /// Run once. A caller-dropped pending future is never retried; the exact
    /// dispatch remains available for abort (or terminal abandonment receipt).
    pub async fn run(&mut self, deadline: impl Future<Output = ()>) -> Option<LevelBatchReceipt> {
        self.dispatch.as_ref()?;
        if self.started {
            return self.complete(Err(self.failure()));
        }
        self.started = true;
        let result = self.await_result(deadline).await;
        self.complete(result)
    }
    pub fn abort(mut self) -> Option<LevelBatchReceipt> {
        self.complete(Err(self.failure()))
    }
}
impl Drop for PreparedOsdLevel<'_> {
    fn drop(&mut self) {
        if let Some(dispatch) = self.dispatch.take()
            && let Some(transport) = &self.transport
        {
            transport.abandon(dispatch.complete(Err(self.failure())));
        }
    }
}
enum Endpoint<'a> {
    Legacy {
        connection: &'a Connection,
        destination: &'a str,
        path: &'static str,
        interface: &'static str,
        method: &'static str,
    },
    #[cfg(feature = "native-backlight")]
    NativeScreen(NativeWire<'a>),
}
struct LevelWire<'a> {
    endpoint: Endpoint<'a>,
    value: i32,
}
impl<'a> LevelWire<'a> {
    fn prepare(
        self,
        controller: &mut OsdController,
        book: &mut ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
    ) -> Result<PreparedOsdLevel<'a>, LevelBatchReceipt> {
        let Some(transport) = controller.prepare_transport(&dispatch, current) else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        let Some((observation, attempt)) = book.start_osd_write(stamp.owner.owner(), stamp.lane)
        else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        Ok(PreparedOsdLevel {
            endpoint: self.endpoint,
            value: self.value,
            dispatch: Some(dispatch),
            transport: Some(transport),
            observation: Some(observation),
            attempt,
            started: false,
        })
    }
}
impl OwnerBinding<'_> {
    pub fn osd_screen_stamp(
        &self,
        controller: &OsdController,
        book: &ObservationBook,
        current: Option<LevelAuthority>,
    ) -> Option<OsdLevelBindingStamp> {
        if self.owner.domain() != Domain::Brightness
            || self.bus != Bus::Session
            || self.service != brightness_wire::SERVICE
            || self.connection.is_closed()
        {
            return None;
        }
        OsdLevelBindingStamp::mint(controller, book, self.owner, current)
    }
    /// The OSD source can request zero, unlike the CC Display slider. Only
    /// the actual current one-use OSD FIFO dispatch is accepted here.
    pub fn prepare_osd_screen(
        &self,
        controller: &mut OsdController,
        book: &mut ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
    ) -> Result<PreparedOsdLevel<'_>, LevelBatchReceipt> {
        let [LevelChange::Brightness(value)] = dispatch.changes() else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        let value = *value;
        if self.owner.domain() != Domain::Brightness
            || self.bus != Bus::Session
            || self.service != brightness_wire::SERVICE
            || !matches!(stamp.level, ConfirmedLevel::Screen(_))
            || !(0..=100).contains(&value)
            || !stamp.valid(controller, book, self.owner, current, &dispatch)
        {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        }
        LevelWire {
            endpoint: Endpoint::Legacy {
                connection: self.connection,
                destination: self.destination.as_str(),
                path: brightness_wire::PATH,
                interface: brightness_wire::INTERFACE,
                method: "setValue",
            },
            value,
        }
        .prepare(controller, book, stamp, current, dispatch)
    }
}
#[cfg(feature = "native-backlight")]
impl NativeScreenBinding<'_> {
    pub fn osd_screen_stamp(
        &self,
        controller: &OsdController,
        book: &ObservationBook,
        current: Option<LevelAuthority>,
    ) -> Option<OsdLevelBindingStamp> {
        self.current_wire(book)?;
        OsdLevelBindingStamp::mint(controller, book, self.owner(), current)
    }
    /// Native command uses the same serial dispatch, cancellation and
    /// exact confirmed-book guards as legacy OSD, but no zero write or
    /// optimistic same-lane reuse without a new actual readback.
    pub fn prepare_osd_screen(
        &self,
        controller: &mut OsdController,
        book: &mut ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
    ) -> Result<PreparedOsdLevel<'_>, LevelBatchReceipt> {
        let [LevelChange::Brightness(value)] = dispatch.changes() else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        let value = *value;
        let Some(wire) = self.current_wire(book) else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        if !matches!(stamp.level, ConfirmedLevel::NativeScreen(..))
            || !(i32::from(MIN_PERCENT)..=i32::from(MAX_PERCENT)).contains(&value)
            || !stamp.valid(controller, book, self.owner(), current, &dispatch)
        {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        }
        LevelWire {
            endpoint: Endpoint::NativeScreen(wire),
            value,
        }
        .prepare(controller, book, stamp, current, dispatch)
    }
}
impl KeyboardBinding<'_> {
    pub fn osd_keyboard_stamp(
        &self,
        controller: &OsdController,
        book: &ObservationBook,
        current: Option<LevelAuthority>,
    ) -> Option<OsdLevelBindingStamp> {
        if self.owner.domain() != Domain::KeyboardBrightness || self.connection.is_closed() {
            return None;
        }
        OsdLevelBindingStamp::mint(controller, book, self.owner, current)
    }
    pub fn prepare_osd_keyboard(
        &self,
        controller: &mut OsdController,
        book: &mut ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
    ) -> Result<PreparedOsdLevel<'_>, LevelBatchReceipt> {
        let [LevelChange::KeyboardBrightness(value)] = dispatch.changes() else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        let value = *value;
        let ConfirmedLevel::Keyboard(level) = stamp.level else {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        };
        if self.owner.domain() != Domain::KeyboardBrightness
            || !(0..=level.maximum).contains(&value)
            || !stamp.valid(controller, book, self.owner, current, &dispatch)
        {
            return Err(dispatch.complete(Err(SubmitError::Rejected)));
        }
        LevelWire {
            endpoint: Endpoint::Legacy {
                connection: self.connection,
                destination: self.destination.as_str(),
                path: keyboard_wire::PATH,
                interface: keyboard_wire::INTERFACE,
                method: "SetBrightness",
            },
            value,
        }
        .prepare(controller, book, stamp, current, dispatch)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{observations::Update, state::BrightnessState};
    use super::*;
    use crate::osd::model::KeyboardLevel;
    #[test]
    fn exact_shared_level_shape_requires_confirmed_enabled_source_and_matching_max() {
        let mut book = ObservationBook::default();
        let session = book.begin_session().unwrap();
        let screen = book
            .bind_owner(session, Domain::Brightness)
            .unwrap()
            .unwrap();
        let keyboard = book
            .bind_owner(session, Domain::KeyboardBrightness)
            .unwrap()
            .unwrap();
        book.signal(
            screen,
            Update::Brightness(BrightnessState {
                enabled: false,
                percent: 0,
            }),
        )
        .unwrap();
        assert_eq!(ConfirmedLevel::from_book(&book, Domain::Brightness), None);
        book.signal(
            screen,
            Update::Brightness(BrightnessState {
                enabled: true,
                percent: 0,
            }),
        )
        .unwrap();
        book.signal(
            keyboard,
            Update::KeyboardBrightness(KeyboardBrightnessState {
                value: 1,
                maximum: 3,
            }),
        )
        .unwrap();
        let levels = Levels {
            brightness: Some(0),
            keyboard: Some(KeyboardLevel {
                value: 1,
                maximum: 3,
            }),
            ..Default::default()
        };
        assert!(
            ConfirmedLevel::from_book(&book, Domain::Brightness)
                .unwrap()
                .matches(&levels)
        );
        assert!(
            ConfirmedLevel::from_book(&book, Domain::KeyboardBrightness)
                .unwrap()
                .matches(&levels)
        );
        assert!(
            !ConfirmedLevel::Keyboard(KeyboardBrightnessState {
                value: 1,
                maximum: 4
            })
            .matches(&levels)
        );
        assert!(!ConfirmedLevel::Screen(1).matches(&levels));
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use crate::{
            notification::presentation::Admission,
            osd::{
                controller::{ReviewedLevelBatch, Turn},
                dbus::OsdBus,
                model::LevelStamp,
            },
        };
        use std::cell::RefCell;
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
            message::{Flags, Header},
        };
        #[derive(Debug, PartialEq, Eq)]
        struct Call {
            member: String,
            value: i32,
            noreply: bool,
        }
        fn capture(header: Header<'_>, value: i32) -> Call {
            Call {
                member: header.member().unwrap().as_str().into(),
                value,
                noreply: header.primary().flags().contains(Flags::NoReplyExpected),
            }
        }
        struct Screen(async_channel::Sender<Call>);
        #[zbus::interface(name = "org.cutefish.Services.Brightness")]
        impl Screen {
            #[zbus(property, name = "brightness")]
            fn brightness(&self) -> i32 {
                5
            }
            #[zbus(property, name = "brightnessEnabled")]
            fn brightness_enabled(&self) -> bool {
                true
            }
            #[zbus(name = "setValue")]
            fn set_value(&self, #[zbus(header)] h: Header<'_>, value: i32) {
                self.0.try_send(capture(h, value)).unwrap();
            }
        }
        struct Keyboard(async_channel::Sender<Call>);
        #[zbus::interface(name = "org.freedesktop.UPower.KbdBacklight")]
        impl Keyboard {
            fn get_max_brightness(&self) -> i32 {
                3
            }
            fn get_brightness(&self) -> i32 {
                1
            }
            fn set_brightness(&self, #[zbus(header)] h: Header<'_>, value: i32) {
                self.0.try_send(capture(h, value)).unwrap();
            }
        }
        async fn perform(
            prepared: Result<PreparedOsdLevel<'_>, LevelBatchReceipt>,
        ) -> LevelBatchReceipt {
            match prepared {
                Ok(mut prep) => prep.run(std::future::pending()).await.unwrap(),
                Err(receipt) => receipt,
            }
        }
        async fn queue(
            controller: &mut OsdController,
            proxy: &zbus::Proxy<'_>,
            authority: LevelAuthority,
            method: &str,
            now: u64,
        ) -> ReviewedLevelBatch {
            let token = RefCell::new(None);
            let call = proxy.call::<_, _, ()>(method, &());
            let consume = controller.wait_one(
                || now,
                || Some(authority),
                |v| {
                    assert!(token.replace(Some(v)).is_none());
                    Ok(())
                },
            );
            let (reply, turn) = futures_lite::future::zip(call, consume).await;
            reply.unwrap();
            assert!(matches!(turn, Turn::Accepted(_)));
            token.into_inner().unwrap()
        }
        #[test]
        #[ignore = "Run isolated: several private P2P calls may intermittently stall"]
        fn actual_osd_fifo_ticket_screen_zero_keyboard_step_and_revoked_owner_no_send() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let (tx, rx) = async_channel::bounded(4);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(brightness_wire::PATH, Screen(tx.clone()))
                    .unwrap()
                    .serve_at(keyboard_wire::PATH, Keyboard(tx))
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
                // Test-only object binding, not a session daemon name claim.
                let bus = OsdBus::register_for_private_peer(&server).await.unwrap();
                let mut controller = OsdController::new(bus);
                let mut book = ObservationBook::default();
                let session = book.begin_session().unwrap();
                let s = book
                    .bind_owner(session, Domain::Brightness)
                    .unwrap()
                    .unwrap();
                let k = book
                    .bind_owner(session, Domain::KeyboardBrightness)
                    .unwrap()
                    .unwrap();
                let screen = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    s,
                    Bus::Session,
                    brightness_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let keyboard = KeyboardBinding::from_verified_owner(
                    &client,
                    &book,
                    k,
                    Bus::System,
                    keyboard_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let t = book.begin_read(s).unwrap().unwrap();
                let read = screen.prepare_screen_read(&mut book, t).unwrap();
                assert!(
                    screen
                        .read_screen(read, std::future::pending())
                        .await
                        .unwrap()
                        .finish(&mut book)
                        .unwrap()
                );
                let t = book.begin_read(k).unwrap().unwrap();
                let read = keyboard.prepare_read(&mut book, t).unwrap();
                assert!(
                    keyboard
                        .read_keyboard(read, std::future::pending())
                        .await
                        .unwrap()
                        .finish(&mut book)
                        .unwrap()
                );
                let confirmed = book.snapshot().unwrap();
                let kb = confirmed.keyboard.unwrap();
                let levels = Levels {
                    brightness: confirmed
                        .brightness
                        .filter(|v| v.enabled)
                        .map(|v| v.percent),
                    keyboard: Some(KeyboardLevel {
                        value: kb.value,
                        maximum: kb.maximum,
                    }),
                    ..Default::default()
                };
                let authority = LevelAuthority {
                    admission: Admission {
                        session_epoch: 1,
                        output_epoch: 1,
                    },
                    stamp: LevelStamp {
                        epoch: 1,
                        revision: 1,
                    },
                };
                assert!(controller.set_admission(Some(authority.admission)));
                assert!(controller.observe_levels(1, authority.stamp, levels));
                controller.activate(Some(authority)).unwrap();
                let proxy = zbus::Proxy::new(
                    &client,
                    ":1.70",
                    crate::osd::dbus::PATH,
                    crate::osd::dbus::SERVICE,
                )
                .await
                .unwrap();
                let screen_stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let keyboard_stamp = keyboard
                    .osd_keyboard_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let token = queue(&mut controller, &proxy, authority, "brightnessDown", 1).await;
                let rapid_token =
                    queue(&mut controller, &proxy, authority, "brightnessUp", 2).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                assert_eq!(dispatch.changes(), &[LevelChange::Brightness(0)]);
                let receipt = perform(screen.prepare_osd_screen(
                    &mut controller,
                    &mut book,
                    screen_stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(receipt.result(), Ok(()));
                assert!(controller.finish_reviewed_batch(receipt, Some(authority)));
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setValue".into(),
                        value: 0,
                        noreply: true
                    }
                );
                assert_eq!(book.snapshot().unwrap().brightness.unwrap().percent, 5);
                assert_eq!(controller.model().confirmed_levels().brightness, Some(5));
                // Same exact active OSD lane can continue without pretending
                // the previous zero setter already changed confirmed state.
                let dispatch = controller
                    .take_reviewed_batch(rapid_token, Some(authority))
                    .unwrap();
                let rapid = perform(screen.prepare_osd_screen(
                    &mut controller,
                    &mut book,
                    screen_stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(rapid.result(), Ok(()));
                assert!(controller.finish_reviewed_batch(rapid, Some(authority)));
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setValue".into(),
                        value: 6,
                        noreply: true
                    }
                );
                assert_eq!(book.snapshot().unwrap().brightness.unwrap().percent, 5);
                let token = queue(
                    &mut controller,
                    &proxy,
                    authority,
                    "keyboardBrightnessUp",
                    2,
                )
                .await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                assert_eq!(dispatch.changes(), &[LevelChange::KeyboardBrightness(2)]);
                let receipt = perform(keyboard.prepare_osd_keyboard(
                    &mut controller,
                    &mut book,
                    keyboard_stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(receipt.result(), Ok(()));
                assert!(controller.finish_reviewed_batch(receipt, Some(authority)));
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "SetBrightness".into(),
                        value: 2,
                        noreply: true
                    }
                );
                assert_eq!(book.snapshot().unwrap().keyboard.unwrap().value, 1);
                let token = queue(&mut controller, &proxy, authority, "brightnessUp", 4).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                // Current aggregate may not yet have been resynchronized:
                // the exact underlying service observation has nevertheless
                // changed, so it cannot dispatch an older stamped action.
                book.signal(
                    s,
                    Update::Brightness(BrightnessState {
                        enabled: true,
                        percent: 5,
                    }),
                )
                .unwrap();
                let rejected = perform(screen.prepare_osd_screen(
                    &mut controller,
                    &mut book,
                    screen_stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(rejected.result(), Err(SubmitError::Rejected));
                assert!(!controller.finish_reviewed_batch(rejected, Some(authority)));
                assert!(controller.is_stopped());
                assert!(rx.try_recv().is_err());
            });
        }

        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn screen_cc_lease_blocks_same_domain_osd_then_fresh_observation_and_exact_rejected_receipt()
         {
            use super::super::super::{interaction::ControlCenter, projection::ModulesStyle};
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let (tx, rx) = async_channel::bounded(4);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(brightness_wire::PATH, Screen(tx.clone()))
                    .unwrap()
                    .serve_at(keyboard_wire::PATH, Keyboard(tx))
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
                let bus = OsdBus::register_for_private_peer(&server).await.unwrap();
                let mut controller = OsdController::new(bus);
                let mut book = ObservationBook::default();
                let session = book.begin_session().unwrap();
                let s = book
                    .bind_owner(session, Domain::Brightness)
                    .unwrap()
                    .unwrap();
                let k = book
                    .bind_owner(session, Domain::KeyboardBrightness)
                    .unwrap()
                    .unwrap();
                let screen = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    s,
                    Bus::Session,
                    brightness_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let keyboard = KeyboardBinding::from_verified_owner(
                    &client,
                    &book,
                    k,
                    Bus::System,
                    keyboard_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let t = book.begin_read(s).unwrap().unwrap();
                let read = screen.prepare_screen_read(&mut book, t).unwrap();
                assert!(
                    screen
                        .read_screen(read, std::future::pending())
                        .await
                        .unwrap()
                        .finish(&mut book)
                        .unwrap()
                );
                book.signal(
                    k,
                    Update::KeyboardBrightness(KeyboardBrightnessState {
                        value: 1,
                        maximum: 3,
                    }),
                )
                .unwrap();
                let levels = Levels {
                    brightness: Some(5),
                    keyboard: Some(KeyboardLevel {
                        value: 1,
                        maximum: 3,
                    }),
                    ..Default::default()
                };
                let mut authority = LevelAuthority {
                    admission: Admission {
                        session_epoch: 1,
                        output_epoch: 1,
                    },
                    stamp: LevelStamp {
                        epoch: 1,
                        revision: 1,
                    },
                };
                assert!(controller.set_admission(Some(authority.admission)));
                assert!(controller.observe_levels(1, authority.stamp, levels.clone()));
                controller.activate(Some(authority)).unwrap();
                let proxy = zbus::Proxy::new(
                    &client,
                    ":1.70",
                    crate::osd::dbus::PATH,
                    crate::osd::dbus::SERVICE,
                )
                .await
                .unwrap();
                let mut cc = ControlCenter::default();
                cc.sync_observations(&book, 0).unwrap();
                cc.open_main(ModulesStyle::Grouped).unwrap();
                let token = cc
                    .review_brightness(&book, s, cc.frame().unwrap().unwrap().pin, 71, 0)
                    .unwrap()
                    .unwrap();
                let prep = screen
                    .prepare_screen_submit(&mut cc, &mut book, token)
                    .unwrap();
                assert!(
                    screen
                        .osd_screen_stamp(&controller, &book, Some(authority))
                        .is_none()
                );
                assert!(
                    keyboard
                        .osd_keyboard_stamp(&controller, &book, Some(authority))
                        .is_some()
                );
                assert!(rx.try_recv().is_err());
                assert_eq!(
                    prep.submit(std::future::pending()).await,
                    Ok(super::super::super::wire_client::Submission::SentNoReply)
                );
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setValue".into(),
                        value: 71,
                        noreply: true
                    }
                );
                assert!(
                    screen
                        .osd_screen_stamp(&controller, &book, Some(authority))
                        .is_none()
                );
                assert!(
                    keyboard
                        .osd_keyboard_stamp(&controller, &book, Some(authority))
                        .is_some()
                );
                assert_eq!(book.snapshot().unwrap().brightness.unwrap().percent, 5);

                // A new validated source observation, even same value, is
                // enough to *review a new* action (not confirm old setter).
                let t = book.begin_read(s).unwrap().unwrap();
                let read = screen.prepare_screen_read(&mut book, t).unwrap();
                assert!(
                    screen
                        .read_screen(read, std::future::pending())
                        .await
                        .unwrap()
                        .finish(&mut book)
                        .unwrap()
                );
                authority.stamp.revision = 2;
                assert!(controller.observe_levels(1, authority.stamp, levels));
                let stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let token = queue(&mut controller, &proxy, authority, "brightnessDown", 1).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                let receipt = perform(screen.prepare_osd_screen(
                    &mut controller,
                    &mut book,
                    stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(receipt.result(), Ok(()));
                assert!(controller.finish_reviewed_batch(receipt, Some(authority)));
                assert_eq!(
                    rx.recv().await.unwrap(),
                    Call {
                        member: "setValue".into(),
                        value: 0,
                        noreply: true
                    }
                );

                // OSD possible effect now blocks reverse CC until a fresh
                // affected screen observation; keyboard remains independent.
                cc.sync_observations(&book, 2).unwrap();
                let blocked = cc
                    .review_brightness(&book, s, cc.frame().unwrap().unwrap().pin, 80, 2)
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    screen.prepare_screen_submit(&mut cc, &mut book, blocked),
                    Err(super::super::super::wire_client::SubmitError::Stale)
                ));
                assert!(book.cc_write_ready(k));
                let t = book.begin_read(s).unwrap().unwrap();
                let read = screen.prepare_screen_read(&mut book, t).unwrap();
                assert!(
                    screen
                        .read_screen(read, std::future::pending())
                        .await
                        .unwrap()
                        .finish(&mut book)
                        .unwrap()
                );
                authority.stamp.revision = 3;
                let confirmed = book.snapshot().unwrap();
                let levels = Levels {
                    brightness: Some(confirmed.brightness.unwrap().percent),
                    keyboard: Some(KeyboardLevel {
                        value: 1,
                        maximum: 3,
                    }),
                    ..Default::default()
                };
                assert!(controller.observe_levels(1, authority.stamp, levels));
                // Existing OSD token was already taken; new CC prepared
                // grant changes exclusion, not the old domain revision.
                let stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let token = queue(&mut controller, &proxy, authority, "brightnessUp", 2).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                cc.sync_observations(&book, 2).unwrap();
                let token = cc
                    .review_brightness(&book, s, cc.frame().unwrap().unwrap().pin, 80, 2)
                    .unwrap()
                    .unwrap();
                let prep = screen
                    .prepare_screen_submit(&mut cc, &mut book, token)
                    .unwrap();
                let rejected = perform(screen.prepare_osd_screen(
                    &mut controller,
                    &mut book,
                    stamp,
                    Some(authority),
                    dispatch,
                ))
                .await;
                assert_eq!(rejected.result(), Err(SubmitError::Rejected));
                assert!(!controller.finish_reviewed_batch(rejected, Some(authority)));
                assert!(controller.is_stopped());
                drop(prep); // never sent this explicitly local review
                assert!(rx.try_recv().is_err());
            });
        }

        // Test-only private socket: transmit the exact no-reply call through
        // real zbus Channel, then keep the local completion pending. This
        // proves cancellation after actual peer entry, not a synthetic setter
        // result or a claim that remote effects can be rolled back.
        #[derive(Debug)]
        struct PauseSocket {
            inner: Channel,
            release: async_channel::Receiver<()>,
        }
        #[derive(Debug)]
        struct PauseWriter {
            inner: zbus::connection::socket::channel::Writer,
            release: async_channel::Receiver<()>,
        }
        impl zbus::connection::socket::Socket for PauseSocket {
            type ReadHalf = zbus::connection::socket::channel::Reader;
            type WriteHalf = PauseWriter;
            fn split(self) -> zbus::connection::socket::Split<Self::ReadHalf, Self::WriteHalf> {
                let (read, write) = self.inner.split().take();
                zbus::connection::socket::Split::new(
                    read,
                    PauseWriter {
                        inner: write,
                        release: self.release,
                    },
                )
            }
        }
        #[zbus::export::async_trait::async_trait]
        impl zbus::connection::socket::WriteHalf for PauseWriter {
            async fn send_message(&mut self, msg: &zbus::Message) -> zbus::Result<()> {
                let pause = msg
                    .header()
                    .member()
                    .is_some_and(|m| m.as_str() == "setValue")
                    && msg
                        .header()
                        .path()
                        .is_some_and(|p| p.as_str() == brightness_wire::PATH);
                self.inner.send_message(msg).await?;
                if pause {
                    let _ = self.release.recv().await;
                }
                Ok(())
            }
            async fn close(&mut self) -> std::io::Result<()> {
                self.inner.close().await
            }
            fn can_pass_unix_fd(&self) -> bool {
                self.inner.can_pass_unix_fd()
            }
        }
        async fn paused_peer() -> (
            Connection,
            Connection,
            async_channel::Receiver<Call>,
            async_channel::Sender<()>,
        ) {
            let (a, b) = Channel::pair();
            let guid = Guid::generate();
            let (tx, rx) = async_channel::bounded(2);
            let (release, waiting) = async_channel::bounded(1);
            let server = Builder::authenticated_socket(a, guid.clone())
                .unwrap()
                .p2p()
                .unique_name(":1.70")
                .unwrap()
                .serve_at(brightness_wire::PATH, Screen(tx))
                .unwrap()
                .build()
                .await
                .unwrap();
            let client = Builder::authenticated_socket(
                PauseSocket {
                    inner: b,
                    release: waiting,
                },
                guid,
            )
            .unwrap()
            .p2p()
            .unique_name(":1.71")
            .unwrap()
            .build()
            .await
            .unwrap();
            (server, client, rx, release)
        }
        async fn paused_controller(
            server: &Connection,
        ) -> (
            OsdController,
            ObservationBook,
            super::super::super::observations::SessionPin,
            OwnerPin,
            LevelAuthority,
        ) {
            let bus = OsdBus::register_for_private_peer(server).await.unwrap();
            let mut controller = OsdController::new(bus);
            let mut book = ObservationBook::default();
            let session = book.begin_session().unwrap();
            let owner = book
                .bind_owner(session, Domain::Brightness)
                .unwrap()
                .unwrap();
            book.signal(
                owner,
                Update::Brightness(BrightnessState {
                    enabled: true,
                    percent: 5,
                }),
            )
            .unwrap();
            let authority = LevelAuthority {
                admission: Admission {
                    session_epoch: 1,
                    output_epoch: 1,
                },
                stamp: LevelStamp {
                    epoch: 1,
                    revision: 1,
                },
            };
            assert!(controller.set_admission(Some(authority.admission)));
            assert!(controller.observe_levels(
                1,
                authority.stamp,
                Levels {
                    brightness: Some(5),
                    ..Default::default()
                }
            ));
            controller.activate(Some(authority)).unwrap();
            (controller, book, session, owner, authority)
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn actual_osd_possible_send_lock_revokes_and_returns_explicit_unknown_receipt() {
            futures_lite::future::block_on(async {
                let (server, client, rx, _release) = paused_peer().await;
                let (mut controller, mut book, session, owner, authority) =
                    paused_controller(&server).await;
                let screen = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    brightness_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let proxy = zbus::Proxy::new(
                    &client,
                    ":1.70",
                    crate::osd::dbus::PATH,
                    crate::osd::dbus::SERVICE,
                )
                .await
                .unwrap();
                let stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let token = queue(&mut controller, &proxy, authority, "brightnessDown", 1).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                let mut prep = screen
                    .prepare_osd_screen(
                        &mut controller,
                        &mut book,
                        stamp,
                        Some(authority),
                        dispatch,
                    )
                    .unwrap();
                assert!(!book.cc_write_ready(owner));
                let (receipt, ()) =
                    futures_lite::future::zip(prep.run(std::future::pending()), async {
                        assert_eq!(
                            rx.recv().await.unwrap(),
                            Call {
                                member: "setValue".into(),
                                value: 0,
                                noreply: true
                            }
                        );
                        // Actual peer saw the setter; local send still waits.
                        assert!(book.revoke_session(session));
                        assert!(!controller.set_admission(None));
                    })
                    .await;
                let receipt = receipt.unwrap();
                assert_eq!(receipt.result(), Err(SubmitError::Unknown));
                assert!(!controller.finish_reviewed_batch(receipt, Some(authority)));
                assert!(controller.is_stopped());
                assert!(controller.reap_abandoned_transport().is_none());
                assert!(prep.run(std::future::pending()).await.is_none());
                assert!(book.snapshot().is_none());
                assert!(rx.try_recv().is_err());
            });
        }
        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn dropped_osd_run_retains_dispatch_and_drop_emits_exact_terminal_unknown() {
            futures_lite::future::block_on(async {
                let (server, client, rx, _release) = paused_peer().await;
                let (mut controller, mut book, session, owner, authority) =
                    paused_controller(&server).await;
                let screen = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    brightness_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let proxy = zbus::Proxy::new(
                    &client,
                    ":1.70",
                    crate::osd::dbus::PATH,
                    crate::osd::dbus::SERVICE,
                )
                .await
                .unwrap();
                let stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let token = queue(&mut controller, &proxy, authority, "brightnessDown", 1).await;
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                let mut prep = screen
                    .prepare_osd_screen(
                        &mut controller,
                        &mut book,
                        stamp,
                        Some(authority),
                        dispatch,
                    )
                    .unwrap();
                // Deliberately cancel only the borrowed run after actual
                // peer entry. The wrapper still owns its dispatch.
                let observed = futures_lite::future::or(
                    async {
                        let r = prep.run(std::future::pending()).await;
                        assert!(r.is_none());
                        false
                    },
                    async {
                        assert_eq!(
                            rx.recv().await.unwrap(),
                            Call {
                                member: "setValue".into(),
                                value: 0,
                                noreply: true
                            }
                        );
                        true
                    },
                )
                .await;
                assert!(observed);
                // Drop the whole wrapper rather than abort; one exact
                // terminal receipt is available from the original controller.
                drop(prep);
                assert!(controller.is_stopped());
                let receipt = controller.reap_abandoned_transport().unwrap();
                assert_eq!(receipt.authority(), authority);
                assert_eq!(receipt.result(), Err(SubmitError::Unknown));
                assert!(controller.reap_abandoned_transport().is_none());
                assert!(controller.is_stopped());
                assert!(!book.cc_write_ready(owner));
                // Owner ABA cannot erase unobserved possible transmission;
                // only the exact affected-value observation restores CC.
                let next = book
                    .bind_owner(session, Domain::Brightness)
                    .unwrap()
                    .unwrap();
                assert!(!book.cc_write_ready(next));
                book.signal(
                    next,
                    Update::Brightness(BrightnessState {
                        enabled: true,
                        percent: 5,
                    }),
                )
                .unwrap();
                assert!(book.cc_write_ready(next));
                assert!(rx.try_recv().is_err());
            });
        }

        #[test]
        #[ignore = "Run isolated: private P2P Channel fixtures may intermittently stall"]
        fn same_lane_explicit_abort_before_send_keeps_prior_unobserved_effect() {
            futures_lite::future::block_on(async {
                let (server, client, rx, release) = paused_peer().await;
                let (mut controller, mut book, _session, owner, authority) =
                    paused_controller(&server).await;
                let screen = OwnerBinding::from_verified_owner(
                    &client,
                    &book,
                    owner,
                    Bus::Session,
                    brightness_wire::SERVICE,
                    ":1.70",
                )
                .unwrap();
                let proxy = zbus::Proxy::new(
                    &client,
                    ":1.70",
                    crate::osd::dbus::PATH,
                    crate::osd::dbus::SERVICE,
                )
                .await
                .unwrap();
                let stamp = screen
                    .osd_screen_stamp(&controller, &book, Some(authority))
                    .unwrap();
                let first = queue(&mut controller, &proxy, authority, "brightnessDown", 1).await;
                let second = queue(&mut controller, &proxy, authority, "brightnessUp", 2).await;
                let dispatch = controller
                    .take_reviewed_batch(first, Some(authority))
                    .unwrap();
                let mut prep = screen
                    .prepare_osd_screen(
                        &mut controller,
                        &mut book,
                        stamp,
                        Some(authority),
                        dispatch,
                    )
                    .unwrap();
                let (receipt, ()) =
                    futures_lite::future::zip(prep.run(std::future::pending()), async {
                        assert_eq!(
                            rx.recv().await.unwrap(),
                            Call {
                                member: "setValue".into(),
                                value: 0,
                                noreply: true
                            }
                        );
                        release.send(()).await.unwrap();
                    })
                    .await;
                let receipt = receipt.unwrap();
                assert_eq!(receipt.result(), Ok(()));
                assert!(controller.finish_reviewed_batch(receipt, Some(authority)));
                assert!(!book.cc_write_ready(owner));
                let dispatch = controller
                    .take_reviewed_batch(second, Some(authority))
                    .unwrap();
                let prep = screen
                    .prepare_osd_screen(
                        &mut controller,
                        &mut book,
                        stamp,
                        Some(authority),
                        dispatch,
                    )
                    .unwrap();
                let receipt = prep.abort().unwrap();
                assert_eq!(receipt.result(), Err(SubmitError::Rejected));
                assert!(!controller.finish_reviewed_batch(receipt, Some(authority)));
                assert!(controller.is_stopped());
                assert!(controller.reap_abandoned_transport().is_none());
                assert!(rx.try_recv().is_err());
                // A new canceled-before-send step cannot erase the previous
                // already-submitted, unobserved effect of the same lane.
                assert!(!book.cc_write_ready(owner));
                book.signal(
                    owner,
                    Update::Brightness(BrightnessState {
                        enabled: true,
                        percent: 5,
                    }),
                )
                .unwrap();
                assert!(book.cc_write_ready(owner));
            });
        }
    }
}
