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
    let mut tokens = vec![];
    for (now, reply) in [(10, &a), (11, &b)] {
        let cmd = bridge.try_command().unwrap();
        let outcome = core.consume(
            &bridge,
            cmd,
            || now,
            || Some(expected),
            |batch| {
                assert_eq!(batch.authority(), expected);
                let [LevelChange::Volume(value)] = batch.changes() else {
                    panic!("wrong typed effects")
                };
                values.push(*value);
                tokens.push(batch);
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
    // Same-revision rapid steps remain FIFO and each has a single dispatch
    // and terminal receipt. No actual device is touched.
    for (batch, expected_value) in tokens.into_iter().zip([0.24, 0.28]) {
        let dispatch = core.take_batch(&bridge, batch, Some(expected)).unwrap();
        let [LevelChange::Volume(value)] = dispatch.changes() else {
            panic!()
        };
        assert!((*value - expected_value).abs() < 1e-9);
        assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(expected)));
    }
    // Fresh same-owner revision accepts queued command against *new* stamp.
    assert!(core.observe_levels(&bridge, 1, authority(1, 2).stamp, levels()));
    let (cmd, reply) = queued(&bridge, Control::ToggleMicrophoneMute);
    let r = core.consume(
        &bridge,
        cmd,
        || 12,
        || Some(authority(1, 2)),
        |batch| {
            assert_eq!(batch.authority(), authority(1, 2));
            assert_eq!(batch.changes(), [LevelChange::MicrophoneMuted(true)]);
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
            |_| panic!("stale authority must not submit"),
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
        |_| panic!("retired lease"),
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
        |_| panic!("dead caller"),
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
        |_| {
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
        |_| Err(SubmitError::Rejected),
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
        |_| panic!("source muted-down no-op"),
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
        |_| Err(SubmitError::Unknown),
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
        |_| {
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
            |_| panic!("old lease"),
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
        |_| panic!("cancelled at clock"),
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

fn accepted_token(
    core: &mut Core,
    bridge: &TestBridge,
    control: Control,
    pin: LevelAuthority,
    now: u64,
) -> ReviewedLevelBatch {
    let (cmd, reply) = queued(bridge, control);
    let mut token = None;
    let r = core.consume(
        bridge,
        cmd,
        || now,
        || Some(pin),
        |batch| {
            token = Some(batch);
            Ok(())
        },
    );
    assert!(matches!(r, Turn::Accepted(_)));
    assert!(reply.try_recv().unwrap().is_ok());
    token.unwrap()
}
#[test]
fn rejected_enqueue_token_never_mints_actual_dispatch() {
    let (mut core, bridge) = ready();
    let pin = authority(1, 1);
    let (cmd, reply) = queued(&bridge, Control::BrightnessUp);
    let mut leaked = None;
    let r = core.consume(
        &bridge,
        cmd,
        || 0,
        || Some(pin),
        |batch| {
            leaked = Some(batch);
            Err(SubmitError::Rejected)
        },
    );
    assert_eq!(r, Turn::Rejected(Reject::OwnerRejected));
    assert_error(&reply);
    assert!(
        core.take_batch(&bridge, leaked.unwrap(), Some(pin))
            .is_none()
    );
    assert!(bridge.live());
    assert!(core.model.snapshot(0).is_none());
    let token = accepted_token(&mut core, &bridge, Control::BrightnessUp, pin, 1);
    let dispatch = core.take_batch(&bridge, token, Some(pin)).unwrap();
    assert!(matches!(dispatch.changes(), [LevelChange::Brightness(_)]));
    assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(pin)));
}
#[test]
fn current_out_of_order_or_second_inflight_stops_dependent_level_chain() {
    for already_dispatched in [false, true] {
        let (mut core, bridge) = ready();
        let pin = authority(1, 1);
        let first = accepted_token(&mut core, &bridge, Control::VolumeUp, pin, 0);
        let second = accepted_token(&mut core, &bridge, Control::VolumeUp, pin, 1);
        if already_dispatched {
            let first = core.take_batch(&bridge, first, Some(pin)).unwrap();
            assert!(core.take_batch(&bridge, second, Some(pin)).is_none());
            assert!(!core.finish_batch(&bridge, first.complete(Ok(())), Some(pin)));
        } else {
            assert!(core.take_batch(&bridge, second, Some(pin)).is_none());
            assert!(core.take_batch(&bridge, first, Some(pin)).is_none());
        }
        assert!(!bridge.live());
        assert!(core.model.snapshot(1).is_none());
    }
}
#[test]
fn new_observation_and_unknown_send_retires_unsent_dependent_batches() {
    for in_flight in [false, true] {
        let (mut core, bridge) = ready();
        let pin = authority(1, 1);
        let first = accepted_token(&mut core, &bridge, Control::VolumeUp, pin, 0);
        let second = accepted_token(&mut core, &bridge, Control::VolumeUp, pin, 1);
        if in_flight {
            let dispatch = core.take_batch(&bridge, first, Some(pin)).unwrap();
            assert!(!core.finish_batch(
                &bridge,
                dispatch.complete(Err(SubmitError::Unknown)),
                Some(pin)
            ));
        } else {
            assert!(!core.observe_levels(&bridge, 1, authority(1, 2).stamp, levels()));
            assert!(
                core.take_batch(&bridge, first, Some(authority(1, 2)))
                    .is_none()
            );
        }
        assert!(core.take_batch(&bridge, second, Some(pin)).is_none());
        assert!(!bridge.live());
        assert!(core.model.snapshot(1).is_none());
    }
}
#[test]
fn old_controller_token_and_receipt_never_touch_recreated_same_authority() {
    let (mut old, bridge) = ready();
    let pin = authority(1, 1);
    let first = accepted_token(&mut old, &bridge, Control::VolumeUp, pin, 0);
    let second = accepted_token(&mut old, &bridge, Control::VolumeUp, pin, 1);
    let dispatch = old.take_batch(&bridge, first, Some(pin)).unwrap();
    old.stop(&bridge);
    let (mut fresh, next) = ready();
    let fresh_token = accepted_token(&mut fresh, &next, Control::VolumeUp, pin, 2);
    assert!(fresh.take_batch(&next, second, Some(pin)).is_none());
    assert!(!fresh.finish_batch(&next, dispatch.complete(Ok(())), Some(pin)));
    assert!(next.live());
    let current = fresh.take_batch(&next, fresh_token, Some(pin)).unwrap();
    assert!(fresh.finish_batch(&next, current.complete(Ok(())), Some(pin)));
}
#[test]
fn exact_cancel_accepted_unsent_token_never_skips_to_next() {
    let (mut core, bridge) = ready();
    let pin = authority(1, 1);
    let first = accepted_token(&mut core, &bridge, Control::BrightnessUp, pin, 0);
    let next = accepted_token(&mut core, &bridge, Control::BrightnessUp, pin, 1);
    assert!(core.cancel_batch(&bridge, first));
    assert!(core.take_batch(&bridge, next, Some(pin)).is_none());
    assert!(!bridge.live());
}
#[test]
fn attached_slider_uses_same_exact_fifo_model_gate_and_stale_pin_is_inert() {
    let (mut core, bridge) = ready();
    let pin = authority(1, 1);
    assert!(core.model.set_placement(Placement::BarItem {
        separate: false,
        module_height: 80
    }));
    let initial = accepted_token(&mut core, &bridge, Control::KeyboardBrightnessUp, pin, 0);
    let dispatch = core.take_batch(&bridge, initial, Some(pin)).unwrap();
    assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(pin)));
    let view = core.model.snapshot(0).unwrap().pin;
    let stale = OsdPin {
        generation: view.generation + 1,
        ..view
    };
    let r = core.apply_action(
        &bridge,
        Action::Slider {
            pin: stale,
            fraction: 0.,
        },
        || 1,
        || Some(pin),
        |_| panic!("wrong view"),
        || true,
    );
    assert_eq!(r, Turn::Rejected(Reject::Unavailable));
    let mut token = None;
    let r = core.apply_action(
        &bridge,
        Action::Slider {
            pin: view,
            fraction: 0.,
        },
        || 2,
        || Some(pin),
        |batch| {
            token = Some(batch);
            Ok(())
        },
        || true,
    );
    assert!(matches!(r, Turn::Accepted(_)));
    let dispatch = core.take_batch(&bridge, token.unwrap(), Some(pin)).unwrap();
    assert_eq!(dispatch.changes(), [LevelChange::KeyboardBrightness(0)]);
    assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(pin)));
    assert_eq!(core.model.confirmed_levels().keyboard.unwrap().value, 9);
}

#[test]
fn screen_zero_is_model_proven_osd_slider_not_raw_cc_value() {
    let (mut core, bridge) = ready();
    let pin = authority(1, 1);
    core.model.set_placement(Placement::BarItem {
        separate: true,
        module_height: 80,
    });
    let first = accepted_token(&mut core, &bridge, Control::BrightnessDown, pin, 0);
    let first = core.take_batch(&bridge, first, Some(pin)).unwrap();
    assert!(core.finish_batch(&bridge, first.complete(Ok(())), Some(pin)));
    let view = core.model.snapshot(0).unwrap().pin;
    let invalid = core.apply_action(
        &bridge,
        Action::Slider {
            pin: view,
            fraction: 1.01,
        },
        || 1,
        || Some(pin),
        |_| panic!("invalid fraction"),
        || true,
    );
    assert_eq!(invalid, Turn::Rejected(Reject::Unavailable));
    let mut token = None;
    let valid = core.apply_action(
        &bridge,
        Action::Slider {
            pin: view,
            fraction: 0.,
        },
        || 2,
        || Some(pin),
        |batch| {
            token = Some(batch);
            Ok(())
        },
        || true,
    );
    assert!(matches!(valid, Turn::Accepted(_)));
    let dispatch = core.take_batch(&bridge, token.unwrap(), Some(pin)).unwrap();
    assert_eq!(dispatch.changes(), [LevelChange::Brightness(0)]);
    assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(pin)));
    assert_eq!(core.model.confirmed_levels().brightness, Some(50));
}
#[test]
fn full_accepted_fifo_rejects_new_step_without_mutation_or_displacing_valid_head() {
    let (mut core, bridge) = ready();
    let pin = authority(1, 1);
    let mut tokens = Vec::new();
    for now in 0..MAX_BATCHES {
        tokens.push(accepted_token(
            &mut core,
            &bridge,
            Control::ToggleMicrophoneMute,
            pin,
            now as u64,
        ));
    }
    let before = core.model.snapshot(MAX_BATCHES as u64).unwrap();
    let (cmd, reply) = queued(&bridge, Control::ToggleMicrophoneMute);
    let r = core.consume(
        &bridge,
        cmd,
        || MAX_BATCHES as u64,
        || Some(pin),
        |_| panic!("full FIFO must not enqueue"),
    );
    assert_eq!(r, Turn::Rejected(Reject::QueueFull));
    assert_error(&reply);
    assert_eq!(core.model.snapshot(MAX_BATCHES as u64).unwrap(), before);
    assert!(bridge.live());
    for token in tokens {
        let dispatch = core.take_batch(&bridge, token, Some(pin)).unwrap();
        assert!(core.finish_batch(&bridge, dispatch.complete(Ok(())), Some(pin)));
    }
    assert!(!core.batches.has_work());
}

#[test]
fn taken_dispatch_loses_actual_send_authority_after_stop_even_same_external_stamp() {
    let (mut old, bridge) = ready();
    let pin = authority(1, 1);
    let old_token = accepted_token(&mut old, &bridge, Control::VolumeUp, pin, 0);
    let old_dispatch = old.take_batch(&bridge, old_token, Some(pin)).unwrap();
    assert!(old.dispatch_current(&bridge, &old_dispatch, Some(pin)));
    assert!(!old.dispatch_current(&bridge, &old_dispatch, Some(authority(1, 2))));
    old.stop(&bridge);
    assert!(!old.dispatch_current(&bridge, &old_dispatch, Some(pin)));
    let (mut fresh, next) = ready();
    let fresh_token = accepted_token(&mut fresh, &next, Control::VolumeUp, pin, 1);
    let fresh_dispatch = fresh.take_batch(&next, fresh_token, Some(pin)).unwrap();
    assert!(!fresh.dispatch_current(&next, &old_dispatch, Some(pin)));
    assert!(fresh.dispatch_current(&next, &fresh_dispatch, Some(pin)));
    assert!(!fresh.finish_batch(&next, old_dispatch.complete(Ok(())), Some(pin)));
    assert!(fresh.dispatch_current(&next, &fresh_dispatch, Some(pin)));
    assert!(fresh.finish_batch(&next, fresh_dispatch.complete(Ok(())), Some(pin)));
}
