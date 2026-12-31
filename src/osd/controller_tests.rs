// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::osd::{
    dbus::test_bridge::{self, TestBridge},
    model::{Control, KeyboardLevel, SoundLevel},
};
use async_channel::Receiver;
use std::cell::{Cell, RefCell};

impl Gate for TestBridge {
    fn live(&self) -> bool {
        self.live()
    }
    fn activate(&self) -> Result<(), Error> {
        TestBridge::activate(self)
    }
    fn deactivate(&self) {
        self.deactivate()
    }
}
fn admission(output: u64) -> Admission {
    Admission {
        session_epoch: 1,
        output_epoch: output,
    }
}
fn authority(epoch: u64, revision: u64) -> LevelAuthority {
    LevelAuthority {
        admission: admission(1),
        stamp: LevelStamp { epoch, revision },
    }
}
fn levels() -> Levels {
    Levels {
        sink: Some(SoundLevel {
            volume: 0.2,
            muted: false,
        }),
        microphone: Some(SoundLevel {
            volume: 0.5,
            muted: false,
        }),
        brightness: Some(50),
        keyboard: Some(KeyboardLevel {
            value: 9,
            maximum: 17,
        }),
        ..Default::default()
    }
}
fn ready() -> (Core, TestBridge) {
    let mut core = Core::default();
    let bridge = test_bridge::new();
    assert!(core.set_admission(&bridge, Some(admission(1))));
    assert!(core.observe_levels(&bridge, 1, authority(1, 1).stamp, levels()));
    assert!(core.activate(&bridge, Some(authority(1, 1))).is_ok());
    (core, bridge)
}
fn queued(bridge: &TestBridge, control: Control) -> (Command, Receiver<Result<(), Error>>) {
    let reply = bridge.enqueue(control).unwrap();
    (bridge.try_command().unwrap(), reply)
}
fn assert_error(reply: &Receiver<Result<(), Error>>) {
    assert!(reply.try_recv().unwrap().is_err())
}
#[test]
fn real_bounded_bridge_serial_controls_submit_at_current_stamp_and_reply_not_confirmation() {
    let (mut core, bridge) = ready();
    // Two commands actually queued before consumption, serial order preserved.
    let a = bridge.enqueue(Control::VolumeUp).unwrap();
    let b = bridge.enqueue(Control::VolumeUp).unwrap();
    let expected = authority(1, 1);
    let mut values = vec![];
    for (now, reply) in [(10, &a), (11, &b)] {
        let cmd = bridge.try_command().unwrap();
        let outcome = core.consume(
            &bridge,
            cmd,
            || now,
            || Some(expected),
            |pin, changes| {
                assert_eq!(pin, expected);
                let [LevelChange::Volume(value)] = changes else {
                    panic!("wrong typed effects")
                };
                values.push(*value);
                Ok(())
            },
        );
        assert!(matches!(
            outcome,
            Turn::Accepted(RequestOutcome::Presented {
                submitted: true,
                ..
            })
        ));
        assert!(reply.try_recv().unwrap().is_ok());
    }
    assert!((values[0] - 0.24).abs() < 1e-9);
    assert!((values[1] - 0.28).abs() < 1e-9);
    assert_eq!(core.model.confirmed_levels().sink.unwrap().volume, 0.2);
    assert!(core.model.snapshot(11).unwrap().pending);
    // Fresh same-owner revision accepts queued command against *new* stamp.
    assert!(core.observe_levels(&bridge, 1, authority(1, 2).stamp, levels()));
    let (cmd, reply) = queued(&bridge, Control::ToggleMicrophoneMute);
    let r = core.consume(
        &bridge,
        cmd,
        || 12,
        || Some(authority(1, 2)),
        |pin, changes| {
            assert_eq!(pin, authority(1, 2));
            assert_eq!(changes, [LevelChange::MicrophoneMuted(true)]);
            Ok(())
        },
    );
    assert!(matches!(r, Turn::Accepted(_)));
    assert!(reply.try_recv().unwrap().is_ok());
}
#[test]
fn stale_dequeue_or_before_submit_rejects_held_and_drains_queue() {
    for mismatch_at in [1, 2] {
        let (mut core, bridge) = ready();
        let (cmd, first) = queued(&bridge, Control::VolumeUp);
        let queued = bridge.enqueue(Control::BrightnessUp).unwrap();
        let calls = Cell::new(0);
        let outcome = core.consume(
            &bridge,
            cmd,
            || 10,
            || {
                calls.set(calls.get() + 1);
                Some(if calls.get() >= mismatch_at {
                    authority(1, 2)
                } else {
                    authority(1, 1)
                })
            },
            |_, _| panic!("stale authority must not submit"),
        );
        assert!(matches!(outcome, Turn::Stopped(Reject::AuthorityLost)));
        assert_error(&first);
        assert!(queued.is_closed());
        assert!(!bridge.live());
        assert!(core.model.snapshot(10).is_none());
    }
}
#[test]
fn owner_loss_rejects_outstanding_and_new_session_never_reuses_closed_lease() {
    let (mut core, bridge) = ready();
    let (cmd, first) = queued(&bridge, Control::BrightnessDown);
    let queued = bridge.enqueue(Control::VolumeUp).unwrap();
    assert!(!core.observe_levels(&bridge, 1, authority(2, 1).stamp, levels()));
    assert!(!bridge.live());
    assert!(queued.is_closed());
    let r = core.consume(
        &bridge,
        cmd,
        || 1,
        || Some(authority(2, 1)),
        |_, _| panic!("retired lease"),
    );
    assert!(matches!(r, Turn::Stopped(_)));
    assert_error(&first);
    assert!(!core.set_admission(&bridge, Some(admission(2))));
    assert!(core.activate(&bridge, Some(authority(2, 1))).is_err());
}
#[test]
fn caller_cancelled_before_action_does_not_stop_unrelated_queue_but_ambiguous_submit_does() {
    let (mut core, bridge) = ready();
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    drop(reply);
    let r = core.consume(
        &bridge,
        cmd,
        || 1,
        || Some(authority(1, 1)),
        |_, _| panic!("dead caller"),
    );
    assert_eq!(r, Turn::Rejected(Reject::Cancelled));
    assert!(bridge.live());
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    let queued = bridge.enqueue(Control::VolumeDown).unwrap();
    let reply = RefCell::new(Some(reply));
    let r = core.consume(
        &bridge,
        cmd,
        || 2,
        || Some(authority(1, 1)),
        |_, _| {
            // An actual typed submission was accepted, but caller canceled while
            // owner callback was in progress: no fabricated receipt or replay.
            reply.borrow_mut().take();
            Ok(())
        },
    );
    assert_eq!(r, Turn::Stopped(Reject::Unconfirmed));
    assert!(!bridge.live());
    assert!(queued.is_closed());
    assert!(core.model.snapshot(2).is_none());
}
#[test]
fn owner_rejection_distinct_from_unknown_and_noop_no_setter() {
    let (mut core, bridge) = ready();
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    let r = core.consume(
        &bridge,
        cmd,
        || 1,
        || Some(authority(1, 1)),
        |_, _| Err(SubmitError::Rejected),
    );
    assert_eq!(r, Turn::Rejected(Reject::OwnerRejected));
    assert_error(&reply);
    assert!(bridge.live());
    assert!(core.model.snapshot(1).is_none());
    let mut muted = levels();
    muted.sink.as_mut().unwrap().muted = true;
    assert!(core.observe_levels(&bridge, 1, authority(1, 2).stamp, muted));
    let (cmd, reply) = queued(&bridge, Control::VolumeDown);
    let r = core.consume(
        &bridge,
        cmd,
        || 2,
        || Some(authority(1, 2)),
        |_, _| panic!("source muted-down no-op"),
    );
    assert!(matches!(
        r,
        Turn::Accepted(RequestOutcome::Presented {
            submitted: false,
            ..
        })
    ));
    assert!(reply.try_recv().unwrap().is_ok());
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    let r = core.consume(
        &bridge,
        cmd,
        || 3,
        || Some(authority(1, 2)),
        |_, _| Err(SubmitError::Unknown),
    );
    assert_eq!(r, Turn::Stopped(Reject::Unconfirmed));
    assert_error(&reply);
    assert!(!bridge.live());
}
#[test]
fn current_authority_changes_during_accepted_submit_never_acknowledges_or_publishes() {
    let (mut core, bridge) = ready();
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    let state = Cell::new(Some(authority(1, 1)));
    let r = core.consume(
        &bridge,
        cmd,
        || 4,
        || state.get(),
        |_, _| {
            state.set(Some(authority(1, 2)));
            Ok(())
        },
    );
    assert_eq!(r, Turn::Stopped(Reject::Unconfirmed));
    assert_error(&reply);
    assert!(!bridge.live());
    assert!(core.model.snapshot(4).is_none());
}

#[test]
fn output_or_session_replacement_terminally_closes_exact_old_queue() {
    for next in [
        None,
        Some(admission(2)),
        Some(Admission {
            session_epoch: 2,
            output_epoch: 1,
        }),
    ] {
        let (mut core, bridge) = ready();
        let (cmd, reply) = queued(&bridge, Control::VolumeUp);
        let queued = bridge.enqueue(Control::VolumeDown).unwrap();
        assert!(!core.set_admission(&bridge, next));
        assert!(!bridge.live());
        assert!(queued.is_closed());
        let turn = core.consume(
            &bridge,
            cmd,
            || 1,
            || Some(authority(1, 1)),
            |_, _| panic!("old lease"),
        );
        assert!(matches!(turn, Turn::Stopped(_)));
        assert_error(&reply);
        assert!(core.model.snapshot(1).is_none());
    }
}
#[test]
fn cannot_activate_without_exact_current_observation_or_adopt_active_queue() {
    let mut core = Core::default();
    let bridge = test_bridge::new();
    assert!(core.activate(&bridge, Some(authority(1, 1))).is_err());
    assert!(!bridge.live());
    assert!(core.set_admission(&bridge, Some(admission(1))));
    assert!(core.observe_levels(&bridge, 1, authority(1, 1).stamp, levels()));
    assert!(core.activate(&bridge, Some(authority(1, 2))).is_err());
    assert!(!bridge.live());
    bridge.activate().unwrap();
    let queued = bridge.enqueue(Control::VolumeUp).unwrap();
    assert!(core.activate(&bridge, Some(authority(1, 1))).is_err());
    assert!(!bridge.live());
    assert!(queued.is_closed());
}
#[test]
fn cancellation_during_clock_before_submission_is_not_sent_to_owner() {
    let (mut core, bridge) = ready();
    let (cmd, reply) = queued(&bridge, Control::VolumeUp);
    let mut held = Some(reply);
    let r = core.consume(
        &bridge,
        cmd,
        || {
            held.take();
            1
        },
        || Some(authority(1, 1)),
        |_, _| panic!("cancelled at clock"),
    );
    assert_eq!(r, Turn::Rejected(Reject::Cancelled));
    assert!(bridge.live());
    assert!(core.model.snapshot(1).is_none());
}

#[test]
fn closed_exact_bridge_cannot_be_activated_even_with_current_levels() {
    let mut core = Core::default();
    let bridge = test_bridge::new();
    assert!(core.set_admission(&bridge, Some(admission(1))));
    assert!(core.observe_levels(&bridge, 1, authority(1, 1).stamp, levels()));
    bridge.deactivate();
    assert!(core.activate(&bridge, Some(authority(1, 1))).is_err());
    assert_eq!(core.phase, Phase::Stopped);
    assert!(core.model.level_authority().is_none());
}
