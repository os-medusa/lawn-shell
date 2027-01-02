// SPDX-License-Identifier: GPL-3.0-only
// Source-derived causal fixtures from pinned Lawn compositor osd.rs and
// Cutefish osd.cpp. No real device, privileged API, or Wayland session.
use super::*;

fn admission(epoch: u64) -> Admission {
    Admission {
        session_epoch: epoch,
        output_epoch: 1,
    }
}
fn levels() -> Levels {
    Levels {
        sink: Some(SoundLevel {
            volume: 0.20,
            muted: false,
        }),
        sink_name: "Fixture output".into(),
        microphone: Some(SoundLevel {
            volume: 0.65,
            muted: false,
        }),
        brightness: Some(50),
        native_brightness: None,
        keyboard: Some(KeyboardLevel {
            value: 9,
            maximum: 17,
        }),
    }
}
fn ready() -> OsdModel {
    let mut model = OsdModel::default();
    model.set_admission(Some(admission(1)));
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        levels()
    ));
    model
}
fn accept(model: &mut OsdModel, control: Control, now: u64) -> (RequestOutcome, Vec<LevelChange>) {
    let mut effects = Vec::new();
    let outcome = model
        .request(control, now, |batch| {
            effects.extend_from_slice(batch);
            Ok::<_, ()>(())
        })
        .unwrap();
    (outcome, effects)
}
fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}
fn volume(model: &OsdModel, now: u64) -> f64 {
    model.snapshot(now).unwrap().fraction.unwrap()
}

#[test]
fn volume_step_pending_is_not_confirmation_and_settle_hide_are_monotonic() {
    let mut model = ready();
    let (outcome, effects) = accept(&mut model, Control::VolumeUp, 0);
    assert_eq!(
        outcome,
        RequestOutcome::Presented {
            kind: Kind::Volume,
            submitted: true
        }
    );
    assert_eq!(effects.len(), 1);
    let LevelChange::Volume(value) = effects[0] else {
        panic!("volume effect")
    };
    approx(value, 0.24);
    approx(volume(&model, 0), 0.24);
    approx(model.confirmed_levels().sink.unwrap().volume, 0.20);
    assert!(model.snapshot(0).unwrap().pending);
    let (_, effects) = accept(&mut model, Control::VolumeUp, 100);
    let LevelChange::Volume(value) = effects[0] else {
        panic!("volume effect")
    };
    approx(value, 0.28);
    let mut reported = levels();
    reported.sink = Some(SoundLevel {
        volume: 0.22,
        muted: false,
    });
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        reported
    ));
    approx(volume(&model, 599), 0.28);
    assert_eq!(model.next_wake_delay_ms(599), Some(1));
    assert!(model.tick(600));
    approx(volume(&model, 600), 0.22);
    assert!(!model.snapshot(600).unwrap().pending);
    assert_eq!(model.next_wake_delay_ms(600), Some(1000));
    assert!(!model.tick(1599));
    assert!(model.tick(1600));
    assert!(model.snapshot(1600).is_none());
    assert_eq!(model.next_wake_delay_ms(1600), None);
}

#[test]
fn mute_volume_and_microphone_source_effect_order_and_noop() {
    let mut model = ready();
    let mut data = levels();
    data.sink = Some(SoundLevel {
        volume: 0.04,
        muted: true,
    });
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        data.clone()
    ));
    let (_, effects) = accept(&mut model, Control::VolumeDown, 0);
    assert!(effects.is_empty());
    assert_eq!(model.snapshot(0).unwrap().icon, Some(Icon::VolumeMuted));
    let (_, effects) = accept(&mut model, Control::VolumeUp, 1);
    assert_eq!(effects[0], LevelChange::Muted(false));
    let LevelChange::Volume(v) = effects[1] else {
        panic!()
    };
    approx(v, 0.08);
    let (_, effects) = accept(&mut model, Control::VolumeDown, 2);
    let LevelChange::Volume(v) = effects[0] else {
        panic!()
    };
    approx(v, 0.04);
    let (_, effects) = accept(&mut model, Control::VolumeDown, 3);
    assert_eq!(
        effects,
        [LevelChange::Volume(0.0), LevelChange::Muted(true)]
    );
    assert_eq!(model.snapshot(3).unwrap().icon, Some(Icon::VolumeMuted));
    let (_, effects) = accept(&mut model, Control::ToggleMute, 4);
    assert_eq!(effects, [LevelChange::Muted(false)]);
    let (_, effects) = accept(&mut model, Control::ToggleMicrophoneMute, 5);
    assert_eq!(effects, [LevelChange::MicrophoneMuted(true)]);
    let mic = model.snapshot(5).unwrap();
    assert_eq!(mic.kind, Kind::Microphone);
    assert_eq!(mic.fraction, Some(0.0));
    assert_eq!(mic.icon, Some(Icon::MicrophoneMuted));
    assert!(!mic.slider_enabled);
    assert!(!model.confirmed_levels().microphone.unwrap().muted);
}

#[test]
fn display_and_keyboard_steps_are_source_rounded_bounded_and_distinct() {
    let mut model = ready();
    let (_, effects) = accept(&mut model, Control::BrightnessUp, 0);
    assert_eq!(effects, [LevelChange::Brightness(56)]);
    let snapshot = model.snapshot(0).unwrap();
    assert_eq!(snapshot.kind, Kind::Brightness);
    approx(snapshot.fraction.unwrap(), 0.56);
    assert_eq!(snapshot.step_positions.len(), 17);
    let (_, effects) = accept(&mut model, Control::BrightnessDown, 1);
    assert_eq!(effects, [LevelChange::Brightness(50)]);
    let (_, effects) = accept(&mut model, Control::KeyboardBrightnessUp, 2);
    assert_eq!(effects, [LevelChange::KeyboardBrightness(12)]);
    let snapshot = model.snapshot(2).unwrap();
    assert_eq!(snapshot.kind, Kind::KeyboardBrightness);
    approx(snapshot.fraction.unwrap(), 12.0 / 17.0);
    assert_eq!(snapshot.step_positions.len(), 10);
    assert_eq!(snapshot.step_positions[0], 0.0);
    assert_eq!(*snapshot.step_positions.last().unwrap(), 1.0);
    let (_, effects) = accept(&mut model, Control::KeyboardBrightnessDown, 3);
    assert_eq!(effects, [LevelChange::KeyboardBrightness(10)]);
}

#[test]
fn failed_submission_missing_authority_invalid_reports_and_stale_source_do_not_fabricate_state() {
    let mut model = OsdModel::default();
    assert_eq!(
        model
            .request(Control::VolumeUp, 0, |_| panic!("no authority"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    model.set_admission(Some(admission(1)));
    let mut invalid = levels();
    invalid.sink = Some(SoundLevel {
        volume: f64::NAN,
        muted: false,
    });
    invalid.brightness = Some(200);
    invalid.keyboard = Some(KeyboardLevel {
        value: 2,
        maximum: 0,
    });
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        invalid
    ));
    for control in [
        Control::VolumeUp,
        Control::BrightnessUp,
        Control::KeyboardBrightnessUp,
    ] {
        assert_eq!(
            model
                .request(control, 1, |_| panic!("invalid level"))
                .unwrap_or_else(|_: ()| unreachable!()),
            RequestOutcome::Unavailable
        );
    }
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        levels()
    ));
    assert_eq!(
        model.request(Control::VolumeUp, 2, |_| Err("rejected")),
        Err("rejected")
    );
    assert!(model.snapshot(2).is_none());
    assert_eq!(model.next_wake_delay_ms(2), None);
    let _ = accept(&mut model, Control::VolumeUp, 3);
    let before = model.snapshot(3).unwrap();
    assert_eq!(
        model.request(Control::VolumeUp, 4, |_| Err("rejected")),
        Err("rejected")
    );
    assert_eq!(model.snapshot(3).unwrap(), before);
    assert!(!model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        levels()
    ));
    assert!(model.forget_levels(1));
    assert!(model.snapshot(4).is_none());
    assert!(!model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 3
        },
        levels()
    ));
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 2,
            revision: 1
        },
        levels()
    ));
    model.set_admission(None);
    assert_eq!(
        model
            .request(Control::VolumeUp, 5, |_| panic!("locked"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    model.set_admission(Some(admission(2)));
    assert!(model.snapshot(5).is_none()); // no stale replay
}

#[test]
fn attached_hold_and_bar_controls_are_exact_pin_scoped_no_floating_input() {
    let mut model = ready();
    let _ = accept(&mut model, Control::VolumeUp, 0);
    let floating = model.snapshot(0).unwrap();
    assert_eq!(floating.size, (WIDTH, HEIGHT));
    assert!(!floating.accepts_input);
    assert!(!model.set_hovered(floating.pin, true, 10));
    assert!(model.set_placement(Placement::BarItem {
        separate: true,
        module_height: 80
    }));
    let _ = accept(&mut model, Control::VolumeUp, 20);
    let attached = model.snapshot(20).unwrap();
    assert_eq!(attached.size, (MODULE_WIDTH, 64));
    assert!(attached.accepts_input);
    assert!(model.set_hovered(attached.pin, true, 100));
    assert!(model.set_pressed(attached.pin, true, 101));
    assert!(model.tick(600)); // settles pending, hover holds view
    assert!(model.snapshot(2000).is_some());
    assert!(model.set_hovered(attached.pin, false, 2000));
    assert!(model.snapshot(4000).is_some()); // still pressed
    assert!(model.set_pressed(attached.pin, false, 4000));
    assert!(model.snapshot(5499).is_some());
    assert!(model.tick(5500));
    assert!(model.snapshot(5500).is_none());
    let _ = accept(&mut model, Control::VolumeUp, 6000);
    let prior = model.snapshot(6000).unwrap().pin;
    let _ = accept(&mut model, Control::BrightnessUp, 6001);
    assert!(!model.set_hovered(prior, true, 6002)); // stale pin
    model.set_bar_controls(BarControls {
        volume: true,
        display: false,
    });
    let (outcome, effects) = accept(&mut model, Control::VolumeUp, 6003);
    assert_eq!(
        outcome,
        RequestOutcome::Suppressed {
            kind: Kind::Volume,
            submitted: true
        }
    );
    assert!(!effects.is_empty());
    assert!(model.snapshot(6003).is_none());
}

#[test]
fn layout_baseline_firmware_observation_and_epoch_loss_never_control_device() {
    let mut model = ready();
    assert!(model.follow_layout(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        "en"
    ));
    assert!(model.snapshot(0).is_none());
    assert!(!model.keyboard_layout_changed(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        "en",
        1
    ));
    assert!(model.keyboard_layout_changed(
        1,
        LevelStamp {
            epoch: 1,
            revision: 3
        },
        "ru",
        2
    ));
    let snapshot = model.snapshot(2).unwrap();
    assert_eq!(snapshot.kind, Kind::KeyboardLayout);
    assert_eq!(snapshot.layout_label.as_deref(), Some("RU"));
    assert!(snapshot.fraction.is_none());
    assert!(!snapshot.accepts_input);
    assert!(!model.set_hovered(snapshot.pin, true, 3));
    assert!(model.tick(1502));
    assert!(model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        1503
    ));
    let snapshot = model.snapshot(1503).unwrap();
    assert_eq!(snapshot.kind, Kind::KeyboardBrightness);
    assert!(!snapshot.pending);
    model.set_admission(None);
    assert!(!model.keyboard_layout_changed(
        1,
        LevelStamp {
            epoch: 1,
            revision: 4
        },
        "de",
        1504
    ));
    model.set_admission(Some(admission(2)));
    assert!(!model.keyboard_layout_changed(
        1,
        LevelStamp {
            epoch: 1,
            revision: 4
        },
        "de",
        1505
    ));
    assert!(model.snapshot(1505).is_none());
    assert!(!model.forget_levels(1));
    assert!(!model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        1506
    ));
}

#[test]
fn slider_only_current_attached_pin_finite_fraction_and_no_unconfirmed_state() {
    let mut model = ready();
    let _ = accept(&mut model, Control::VolumeUp, 0);
    let floating = model.snapshot(0).unwrap().pin;
    assert_eq!(
        model
            .move_slider(floating, 0.5, 0, |_| panic!("floating slider"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    assert!(model.set_placement(Placement::BarItem {
        separate: false,
        module_height: 80
    }));
    let _ = accept(&mut model, Control::VolumeUp, 1);
    let pin = model.snapshot(1).unwrap().pin;
    assert_eq!(
        model
            .move_slider(pin, f64::NAN, 2, |_| panic!("invalid slider"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    let mut effects = Vec::new();
    let outcome = model
        .move_slider(pin, 0.0, 2, |batch| {
            effects.extend_from_slice(batch);
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(
        outcome,
        RequestOutcome::Presented {
            kind: Kind::Volume,
            submitted: true
        }
    );
    assert_eq!(
        effects,
        [LevelChange::Volume(0.0), LevelChange::Muted(true)]
    );
    assert_eq!(model.snapshot(2).unwrap().pin, pin);
    assert!(!model.confirmed_levels().sink.unwrap().muted);
    let _ = accept(&mut model, Control::ToggleMicrophoneMute, 3);
    let mic = model.snapshot(3).unwrap().pin;
    assert_eq!(
        model
            .move_slider(mic, 0.5, 4, |_| panic!("microphone slider"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    assert_eq!(
        model
            .move_slider(pin, 0.5, 4, |_| panic!("stale slider"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
}

#[test]
fn changed_keyboard_range_revokes_pending_old_slider_and_zero_admission_is_inert() {
    let mut model = ready();
    assert!(model.set_placement(Placement::BarItem {
        separate: false,
        module_height: 80
    }));
    let _ = accept(&mut model, Control::KeyboardBrightnessUp, 0);
    let old = model.snapshot(0).unwrap().pin;
    let mut changed = levels();
    changed.keyboard = Some(KeyboardLevel {
        value: 1,
        maximum: 3,
    });
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        changed
    ));
    assert!(model.snapshot(1).is_none());
    assert_eq!(
        model
            .move_slider(old, 1.0, 1, |_| panic!("old range"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
    assert!(model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        2
    ));
    let current = model.snapshot(2).unwrap();
    approx(current.fraction.unwrap(), 1.0 / 3.0);
    assert_eq!(current.step_positions.len(), 4);
    assert!(!current.pending);
    model.set_admission(Some(Admission {
        session_epoch: 0,
        output_epoch: 1,
    }));
    assert!(model.snapshot(2).is_none());
    assert_eq!(
        model
            .request(Control::BrightnessUp, 3, |_| panic!("zero admission"))
            .unwrap_or_else(|_: ()| unreachable!()),
        RequestOutcome::Unavailable
    );
}

#[test]
fn session_replacement_requires_fresh_level_and_layout_authority_output_change_does_not() {
    let mut model = ready();
    let stamp = |epoch, revision| LevelStamp { epoch, revision };
    assert!(model.follow_layout(1, stamp(1, 1), "en"));
    assert!(model.keyboard_layout_changed(1, stamp(1, 2), "ru", 1));
    model.set_admission(Some(Admission {
        session_epoch: 1,
        output_epoch: 2,
    }));
    assert!(model.snapshot(2).is_none());
    assert!(!accept(&mut model, Control::VolumeUp, 2).1.is_empty());
    assert!(!model.keyboard_layout_changed(1, stamp(1, 2), "en", 3));
    assert!(model.keyboard_layout_changed(1, stamp(1, 3), "de", 3));
    model.set_admission(None);
    assert!(model.confirmed_levels().sink.is_none());
    assert!(!model.observe_levels(1, stamp(2, 1), levels()));
    model.set_admission(Some(admission(2)));
    assert!(!model.observe_levels(1, stamp(2, 2), levels()));
    assert!(!model.observe_levels(2, stamp(1, 99), levels()));
    assert_eq!(
        accept(&mut model, Control::VolumeUp, 4),
        (RequestOutcome::Unavailable, vec![])
    );
    assert!(!model.follow_layout(1, stamp(2, 2), "ru"));
    assert!(!model.follow_layout(2, stamp(1, 99), "ru"));
    assert!(!model.keyboard_layout_changed(2, stamp(2, 1), "de", 5));
    assert!(model.follow_layout(2, stamp(2, 1), "en"));
    assert!(!model.keyboard_layout_changed(1, stamp(2, 2), "de", 6));
    assert!(model.keyboard_layout_changed(2, stamp(2, 2), "ru", 6));
    assert!(model.observe_levels(2, stamp(2, 1), levels()));
    assert!(!accept(&mut model, Control::VolumeUp, 7).1.is_empty());
}

#[test]
fn layout_owner_replacement_same_label_and_loss_revoke_exact_old_frame() {
    let mut model = ready();
    let stamp = |epoch, revision| LevelStamp { epoch, revision };
    assert!(model.follow_layout(1, stamp(1, 1), "en"));
    assert!(model.keyboard_layout_changed(1, stamp(1, 2), "ru", 0));
    assert!(model.snapshot(0).is_some());
    assert!(model.follow_layout(1, stamp(2, 1), "ru"));
    assert!(model.snapshot(1).is_none());
    assert!(!model.keyboard_layout_changed(1, stamp(1, 3), "en", 2));
    assert!(model.keyboard_layout_changed(1, stamp(2, 2), "en", 3));
    assert!(!model.forget_layout(1, 1));
    assert!(model.snapshot(3).is_some());
    assert!(model.forget_layout(1, 2));
    assert!(model.snapshot(4).is_none());
    assert!(!model.keyboard_layout_changed(1, stamp(2, 3), "de", 4));
    assert!(!model.follow_layout(1, stamp(2, 3), "de"));
    assert!(model.follow_layout(1, stamp(3, 1), "de"));
    assert!(model.snapshot(4).is_none());
}

#[test]
fn firmware_same_observation_does_not_reopen_or_extend() {
    let mut model = ready();
    assert!(model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        0
    ));
    let first = model.snapshot(0).unwrap();
    assert!(!model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        1000
    ));
    assert_eq!(model.snapshot(1000).unwrap().pin, first.pin);
    assert!(model.tick(HIDE_DELAY_MS));
    assert!(model.snapshot(HIDE_DELAY_MS).is_none());
    assert!(!model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        HIDE_DELAY_MS + 1
    ));
    assert!(model.snapshot(HIDE_DELAY_MS + 1).is_none());
}

#[test]
fn firmware_requires_current_revision_owner_and_output_admission() {
    let mut model = ready();
    let original = admission(1);
    let stamp = |epoch, revision| LevelStamp { epoch, revision };
    assert!(!model.keyboard_brightness_changed_by_firmware(original, stamp(1, 2), 0));
    let mut changed = levels();
    changed.keyboard = Some(KeyboardLevel {
        value: 3,
        maximum: 17,
    });
    assert!(model.observe_levels(1, stamp(1, 2), changed.clone()));
    assert!(!model.keyboard_brightness_changed_by_firmware(original, stamp(1, 1), 1));
    assert!(model.snapshot(1).is_none());
    let changed_output = Admission {
        session_epoch: 1,
        output_epoch: 2,
    };
    model.set_admission(Some(changed_output));
    // Confirmed hardware observation survives output-only move. The captured
    // event does not; neither old nor re-labeled current output can reopen.
    assert_eq!(model.confirmed_levels().keyboard, changed.keyboard);
    assert!(!model.keyboard_brightness_changed_by_firmware(original, stamp(1, 2), 2));
    assert!(!model.keyboard_brightness_changed_by_firmware(changed_output, stamp(1, 2), 2));
    assert!(model.observe_levels(1, stamp(1, 3), changed.clone()));
    assert!(!model.keyboard_brightness_changed_by_firmware(original, stamp(1, 3), 3));
    assert!(model.keyboard_brightness_changed_by_firmware(changed_output, stamp(1, 3), 3));
    let current = model.snapshot(3).unwrap();
    approx(current.fraction.unwrap(), 3. / 17.);
    assert!(!current.pending);
    assert!(!model.keyboard_brightness_changed_by_firmware(changed_output, stamp(1, 3), 4));
    assert_eq!(model.snapshot(4).unwrap().pin, current.pin);
    assert!(model.forget_levels(1));
    assert!(!model.keyboard_brightness_changed_by_firmware(changed_output, stamp(1, 3), 5));
    assert!(model.observe_levels(1, stamp(2, 1), changed.clone()));
    assert!(!model.keyboard_brightness_changed_by_firmware(changed_output, stamp(1, 4), 6));
    assert!(model.keyboard_brightness_changed_by_firmware(changed_output, stamp(2, 1), 6));
}
#[test]
fn firmware_fresh_confirmation_retires_only_keyboard_optimism() {
    let mut model = ready();
    let (_, volume) = accept(&mut model, Control::VolumeUp, 0);
    assert!(!volume.is_empty());
    let (_, keyboard) = accept(&mut model, Control::KeyboardBrightnessUp, 1);
    assert!(!keyboard.is_empty());
    let mut changed = levels();
    changed.keyboard = Some(KeyboardLevel {
        value: 2,
        maximum: 17,
    });
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        changed.clone()
    ));
    assert!(model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        2
    ));
    let snapshot = model.snapshot(2).unwrap();
    assert!(!snapshot.pending);
    approx(snapshot.fraction.unwrap(), 2. / 17.);
    assert_eq!(model.confirmed_levels().keyboard, changed.keyboard);
    let (_, effects) = accept(&mut model, Control::VolumeUp, 3);
    let LevelChange::Volume(value) = effects[0] else {
        panic!("expected volume")
    };
    approx(value, 0.28); // earlier volume target survives firmware event
    model.set_admission(None);
    assert!(model.snapshot(3).is_none());
    assert!(!model.keyboard_brightness_changed_by_firmware(
        admission(1),
        LevelStamp {
            epoch: 1,
            revision: 2
        },
        4
    ));
}

#[test]
fn newer_accepted_keyboard_action_retires_older_firmware_candidate_only() {
    let mut model = ready();
    let a = admission(1);
    let stamp = |revision| LevelStamp { epoch: 1, revision };
    let (_, effects) = accept(&mut model, Control::KeyboardBrightnessUp, 0);
    assert!(!effects.is_empty());
    let latest = model.snapshot(0).unwrap();
    assert!(latest.pending);
    assert!(!model.keyboard_brightness_changed_by_firmware(a, stamp(1), 1));
    assert_eq!(model.snapshot(1).unwrap(), latest);
    let updated = levels();
    assert!(model.observe_levels(1, stamp(2), updated));
    assert!(model.keyboard_brightness_changed_by_firmware(a, stamp(2), 2));
    assert!(!model.snapshot(2).unwrap().pending);
    assert!(model.observe_levels(1, stamp(3), levels()));
    assert_eq!(
        model.request(Control::KeyboardBrightnessUp, 3, |_| Err("owner rejected")),
        Err("owner rejected")
    );
    // Rejected commands and unrelated device requests do not retire candidate.
    let _ = accept(&mut model, Control::VolumeUp, 4);
    assert!(model.keyboard_brightness_changed_by_firmware(a, stamp(3), 5));
}
#[test]
fn accepted_attached_keyboard_slider_retires_prior_observation_event() {
    let mut model = ready();
    let a = admission(1);
    model.set_placement(Placement::BarItem {
        separate: false,
        module_height: 80,
    });
    let _ = accept(&mut model, Control::KeyboardBrightnessUp, 0);
    let pin = model.snapshot(0).unwrap().pin;
    let stamp = LevelStamp {
        epoch: 1,
        revision: 2,
    };
    assert!(model.observe_levels(1, stamp, levels()));
    assert!(matches!(
        model
            .move_slider(pin, 0.25, 1, |_| Ok::<_, ()>(()))
            .unwrap(),
        RequestOutcome::Presented { .. }
    ));
    let latest = model.snapshot(1).unwrap();
    assert!(latest.pending);
    assert!(!model.keyboard_brightness_changed_by_firmware(a, stamp, 2));
    assert_eq!(model.snapshot(2).unwrap(), latest);
}
