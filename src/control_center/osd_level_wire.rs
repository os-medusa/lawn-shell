// SPDX-License-Identifier: GPL-3.0-only
//! Shared screen/keyboard setters for the OSD's actual model-approved serial
//! batch lease, not an arbitrary integer setter. Source pinned compositor
//! menubar/brightness.rs: setValue(i32), UPower SetBrightness(i32), both
//! NoReplyExpected. The same OwnerBinding/KeyboardBinding used to obtain
//! confirmed level observations carries the exact caller-owned connection.
//! No second service/connection/worker, no hardware result inference.
use super::{
    adapters::Bus,
    brightness_wire,
    keyboard_wire::{self, KeyboardBinding},
    observations::{Domain, ObservationBook, OwnerPin, OwnerRevision},
    state::KeyboardBrightnessState,
    wire_client::OwnerBinding,
};
use crate::osd::{
    controller::{
        LevelAuthority, LevelBatchDispatch, LevelBatchReceipt, OsdController, SubmitError,
    },
    model::{LevelChange, Levels},
};
use std::future::Future;
use zbus::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmedLevel {
    Screen(i32),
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
    owner: OwnerRevision,
    level: ConfirmedLevel,
}
impl ConfirmedLevel {
    fn from_book(book: &ObservationBook, domain: Domain) -> Option<Self> {
        let state = book.snapshot()?;
        match domain {
            Domain::Brightness => state
                .brightness
                .filter(|v| v.enabled)
                .map(|v| Self::Screen(v.percent)),
            Domain::KeyboardBrightness => state.keyboard.filter(|v| v.valid()).map(Self::Keyboard),
            _ => None,
        }
    }
    fn matches(self, levels: &Levels) -> bool {
        match self {
            Self::Screen(value) => levels.brightness == Some(value),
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
        if !book.cc_write_ready(owner) {
            return None;
        }
        let stamp = book.owner_revision(owner)?;
        let level = ConfirmedLevel::from_book(book, owner.domain())?;
        level
            .matches(controller.model().confirmed_levels())
            .then_some(Self {
                authority,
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
            && self.owner.owner() == owner
            && book.revision_current(self.owner)
            && book.cc_write_ready(owner)
            && ConfirmedLevel::from_book(book, owner.domain()) == Some(self.level)
            && self.level.matches(controller.model().confirmed_levels())
            && controller.dispatch_current(dispatch, current)
    }
}
async fn no_reply(
    connection: &Connection,
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
    value: i32,
    deadline: impl Future<Output = ()>,
) -> Result<(), SubmitError> {
    if connection.is_closed() {
        return Err(SubmitError::Rejected);
    }
    // Deadline/cancellation after actual submission is ambiguous; terminal
    // receipt, never retry. Source sends ordinary authorized no-reply calls,
    // no interactive auth flag, no device or pathname fallback.
    futures_lite::future::or(
        async {
            deadline.await;
            Err(SubmitError::Unknown)
        },
        async {
            let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(connection)
                .destination(destination)
                .map_err(|_| SubmitError::Rejected)?
                .path(path)
                .map_err(|_| SubmitError::Rejected)?
                .interface(interface)
                .map_err(|_| SubmitError::Rejected)?
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await
                .map_err(|_| SubmitError::Unknown)?;
            proxy
                .call_noreply(method, &(value,))
                .await
                .map_err(|_| SubmitError::Unknown)
        },
    )
    .await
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
    pub async fn submit_osd_screen(
        &self,
        controller: &OsdController,
        book: &ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
        deadline: impl Future<Output = ()>,
    ) -> LevelBatchReceipt {
        let [LevelChange::Brightness(value)] = dispatch.changes() else {
            return dispatch.complete(Err(SubmitError::Rejected));
        };
        let value = *value;
        if self.owner.domain() != Domain::Brightness
            || self.bus != Bus::Session
            || self.service != brightness_wire::SERVICE
            || !matches!(stamp.level, ConfirmedLevel::Screen(_))
            || !(0..=100).contains(&value)
            || !stamp.valid(controller, book, self.owner, current, &dispatch)
        {
            return dispatch.complete(Err(SubmitError::Rejected));
        }
        let result = no_reply(
            self.connection,
            self.destination.as_str(),
            brightness_wire::PATH,
            brightness_wire::INTERFACE,
            "setValue",
            value,
            deadline,
        )
        .await;
        dispatch.complete(result)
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
    pub async fn submit_osd_keyboard(
        &self,
        controller: &OsdController,
        book: &ObservationBook,
        stamp: OsdLevelBindingStamp,
        current: Option<LevelAuthority>,
        dispatch: LevelBatchDispatch,
        deadline: impl Future<Output = ()>,
    ) -> LevelBatchReceipt {
        let [LevelChange::KeyboardBrightness(value)] = dispatch.changes() else {
            return dispatch.complete(Err(SubmitError::Rejected));
        };
        let value = *value;
        let ConfirmedLevel::Keyboard(level) = stamp.level else {
            return dispatch.complete(Err(SubmitError::Rejected));
        };
        if self.owner.domain() != Domain::KeyboardBrightness
            || !(0..=level.maximum).contains(&value)
            || !stamp.valid(controller, book, self.owner, current, &dispatch)
        {
            return dispatch.complete(Err(SubmitError::Rejected));
        }
        let result = no_reply(
            self.connection,
            self.destination.as_str(),
            keyboard_wire::PATH,
            keyboard_wire::INTERFACE,
            "SetBrightness",
            value,
            deadline,
        )
        .await;
        dispatch.complete(result)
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
                let dispatch = controller
                    .take_reviewed_batch(token, Some(authority))
                    .unwrap();
                assert_eq!(dispatch.changes(), &[LevelChange::Brightness(0)]);
                let receipt = screen
                    .submit_osd_screen(
                        &controller,
                        &book,
                        screen_stamp,
                        Some(authority),
                        dispatch,
                        std::future::pending(),
                    )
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
                let receipt = keyboard
                    .submit_osd_keyboard(
                        &controller,
                        &book,
                        keyboard_stamp,
                        Some(authority),
                        dispatch,
                        std::future::pending(),
                    )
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
                let token = queue(&mut controller, &proxy, authority, "brightnessUp", 3).await;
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
                let rejected = screen
                    .submit_osd_screen(
                        &controller,
                        &book,
                        screen_stamp,
                        Some(authority),
                        dispatch,
                        std::future::pending(),
                    )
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
                let receipt = screen
                    .submit_osd_screen(
                        &controller,
                        &book,
                        stamp,
                        Some(authority),
                        dispatch,
                        std::future::pending(),
                    )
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
                let rejected = screen
                    .submit_osd_screen(
                        &controller,
                        &book,
                        stamp,
                        Some(authority),
                        dispatch,
                        std::future::pending(),
                    )
                    .await;
                assert_eq!(rejected.result(), Err(SubmitError::Rejected));
                assert!(!controller.finish_reviewed_batch(rejected, Some(authority)));
                assert!(controller.is_stopped());
                drop(prep); // never sent this explicitly local review
                assert!(rx.try_recv().is_err());
            });
        }
    }
}
