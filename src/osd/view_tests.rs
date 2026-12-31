// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic GPUI content tests only; no real session, native OSD role or device.
use super::*;
use crate::notification::presentation::Admission;
use crate::osd::model::{Control, LevelStamp, Levels, OsdModel, SoundLevel};
use gpui::{Context, Render, TestAppContext};

#[test]
fn exact_pill_bounds_and_invalid_fraction() {
    assert_eq!(fill_width(0.), Some(22.));
    assert_eq!(fill_width(1.), Some(248.));
    assert_eq!(fill_width(0.5), Some(135.));
    assert!(fill_width(-0.01).is_none());
    assert!(fill_width(f64::NAN).is_none());
}

struct Fixture {
    current: Option<OsdPin>,
    snapshot: Snapshot,
}
impl Render for Fixture {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        floating_content(self.current, &self.snapshot, w, cx).unwrap_or_else(div)
    }
}
#[gpui::test]
fn stock_toolkit_floating_content_exact_pin_and_lock_inert(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let admission = Admission {
        session_epoch: 1,
        output_epoch: 2,
    };
    let mut model = OsdModel::default();
    model.set_admission(Some(admission));
    assert!(model.observe_levels(
        1,
        LevelStamp {
            epoch: 1,
            revision: 1
        },
        Levels {
            sink: Some(SoundLevel {
                volume: 0.5,
                muted: false
            }),
            ..Default::default()
        }
    ));
    model
        .request(Control::VolumeUp, 0, |_| Ok::<_, ()>(()))
        .unwrap();
    let snapshot = model.snapshot(0).unwrap();
    let (host, visual) = cx.add_window_view(|_, _| Fixture {
        current: Some(snapshot.pin),
        snapshot,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let panel = visual.debug_bounds("osd-floating-content").unwrap();
    let track = visual.debug_bounds("osd-floating-track").unwrap();
    assert_eq!(panel.size.width, px(280.));
    assert_eq!(panel.size.height, px(54.));
    assert_eq!(track.size.width, px(248.));
    assert_eq!(track.size.height, px(22.));
    host.update(visual, |h, cx| {
        h.current = None;
        cx.notify();
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(visual.debug_bounds("osd-floating-track").is_none());
    visual.update(|w, cx| {
        // Model pin alone is not a receipt; no host-side native activation occurs.
        let mut model = OsdModel::default();
        model.set_admission(Some(admission));
        assert!(model.follow_layout(
            1,
            LevelStamp {
                epoch: 1,
                revision: 1
            },
            "en"
        ));
        assert!(model.keyboard_layout_changed(
            1,
            LevelStamp {
                epoch: 1,
                revision: 2
            },
            "ru",
            1
        ));
        let label = model.snapshot(1).unwrap();
        assert!(floating_content(Some(label.pin), &label, w, cx).is_some());
        model.set_admission(None);
        assert!(floating_content(None, &label, w, cx).is_none());
    });
}
