use super::*;
use crate::panel::view::{Dispatch, strip_with_tray};
use crate::panel::{
    model::{Observation, PanelModel, Session},
    tray,
};
use gpui::{Context, Modifiers, Render, TestAppContext, point};
use std::cell::RefCell;
fn key(n: u64) -> TrayKey {
    TrayKey {
        service_epoch: 1,
        binding: n,
    }
}
fn item(n: u64, status: &str) -> tray::Observation<'_> {
    tray::Observation {
        key: key(n),
        title: "Tray item",
        id: "tray",
        status,
        icon_name: "/not/a/permitted/path",
        attention_icon_name: "",
        icons: &[tray::RawPixmap {
            width: 1,
            height: 1,
            argb: &[128, 12, 34, 56],
        }],
        attention_icons: &[],
    }
}
fn data() -> Vec<tray::Presented> {
    tray::project(&[
        item(1, "Active"),
        item(2, "Passive"),
        item(3, "NeedsAttention"),
    ])
    .unwrap()
}
fn observe(
    model: &mut PanelModel,
    session: Session,
    revision: u64,
    rows: &[tray::Presented],
) -> Projection {
    assert!(model.observe(
        session,
        revision,
        Observation {
            menu: None,
            statuses: vec![],
            tray: rows.iter().map(|r| r.row.clone()).collect(),
            clock: None,
            control_center: false,
            user_menu: false
        }
    ));
    model.project().unwrap()
}
struct Fixture {
    p: Projection,
    pin: FramePin,
    visuals: Rc<RefCell<TrayVisuals>>,
    dispatch: Dispatch,
}
impl Render for Fixture {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        strip_with_tray(
            &self.p,
            self.pin,
            &self.visuals.borrow(),
            self.dispatch.clone(),
            w,
            cx,
        )
    }
}
#[gpui::test]
fn exact_16px_art_and_40px_slots_passive_hidden_and_old_frame_revoked(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init); // No shared theme admission: fixture uses in-memory pixmaps only.
    let mut model = PanelModel::default();
    let session = Session {
        connection: 1,
        generation: 1,
    };
    assert!(model.begin(session));
    let rows = data();
    let p = observe(&mut model, session, 1, &rows);
    let pin = FramePin {
        stamp: p.stamp,
        serial: 1,
    };
    let mut visuals = TrayVisuals::default();
    assert!(visuals.bind(&model, pin, rows));
    let old_image = visuals.assets[0].image.as_ref().unwrap().clone();
    assert_eq!(old_image.status(), ImageStatus::Ready);
    assert!(old_image.source().as_os_str().is_empty());
    let old_guard = visuals.guard.clone();
    let state = Rc::new(RefCell::new(visuals));
    let fixture = state.clone();
    let sink = Rc::new(RefCell::new(vec![]));
    let emitted = sink.clone();
    let initial = p.clone();
    let (host, visual) = cx.add_window_view(move |_, _| Fixture {
        p: initial,
        pin,
        visuals: fixture,
        dispatch: Rc::new(move |i, _| emitted.borrow_mut().push(i)),
    });
    visual.simulate_accessibility_activation();
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let first = visual.debug_bounds("panel-tray-1-1").unwrap();
    let third = visual.debug_bounds("panel-tray-1-3").unwrap();
    assert!(third.right() <= first.left());
    assert_eq!(f32::from(first.size.width), 40.);
    assert!(visual.debug_bounds("panel-tray-1-2").is_none());
    visual.simulate_click(
        point(
            first.left() + first.size.width / 2.,
            first.top() + first.size.height / 2.,
        ),
        Modifiers::default(),
    );
    assert_eq!(
        sink.borrow().as_slice(),
        &[Intent {
            stamp: p.stamp,
            operation: Operation::Tray(key(1))
        }]
    );
    assert!(model.current_proposal(&sink.borrow()[0]));
    assert!(state.borrow_mut().retire(pin));
    assert_eq!(old_guard.get(), None);
    assert_eq!(old_image.status(), ImageStatus::Null);
    assert!(!state.borrow_mut().bind(&model, pin, data()));
    visual.simulate_click(
        point(
            first.left() + first.size.width / 2.,
            first.top() + first.size.height / 2.,
        ),
        Modifiers::default(),
    );
    assert_eq!(sink.borrow().len(), 1);
    visual.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(visual.debug_bounds("panel-tray-1-1").is_none());
    let next = FramePin {
        stamp: p.stamp,
        serial: 2,
    };
    assert!(state.borrow_mut().bind(&model, next, data()));
    assert!(!state.borrow_mut().retire(pin));
    assert_eq!(state.borrow().guard.get(), Some(next));
}
#[gpui::test]
fn malformed_newer_frame_fails_closed_and_snapshot_mismatch_no_old_assets(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let mut model = PanelModel::default();
    let session = Session {
        connection: 1,
        generation: 1,
    };
    assert!(model.begin(session));
    let rows = data();
    let p = observe(&mut model, session, 1, &rows);
    let old = FramePin {
        stamp: p.stamp,
        serial: 1,
    };
    let mut visuals = TrayVisuals::default();
    assert!(visuals.bind(&model, old, rows));
    let prior = visuals.assets[0].image.as_ref().unwrap().clone();
    let mut wrong = data();
    wrong[0].row.key = key(3);
    let newer = FramePin {
        stamp: p.stamp,
        serial: 2,
    };
    assert!(!visuals.bind(&model, newer, wrong));
    assert_eq!(prior.status(), ImageStatus::Null);
    assert_eq!(visuals.guard.get(), None);
    assert!(!visuals.bind(&model, old, data()));
    assert!(!visuals.bind(&model, newer, data()));
    let mut malformed = data();
    malformed[0].pixmap.as_mut().unwrap().rgba.pop();
    let frame = FramePin {
        stamp: p.stamp,
        serial: 3,
    };
    assert!(!visuals.bind(&model, frame, malformed));
    assert!(model.withdraw(session));
    assert!(!visuals.bind(
        &model,
        FramePin {
            stamp: p.stamp,
            serial: 4
        },
        data()
    ));
}

#[gpui::test]
fn source_draw_cap_selects_first_32_exact_rows(cx: &mut TestAppContext) {
    cx.update(lawn_toolkit::ui::init);
    let mut model = PanelModel::default();
    let session = Session {
        connection: 1,
        generation: 1,
    };
    assert!(model.begin(session));
    let observed = (1..=33).map(|n| item(n, "Active")).collect::<Vec<_>>();
    let rows = tray::project(&observed).unwrap();
    let p = observe(&mut model, session, 1, &rows);
    let mut visuals = TrayVisuals::default();
    assert!(visuals.bind(
        &model,
        FramePin {
            stamp: p.stamp,
            serial: 1
        },
        rows
    ));
    assert_eq!(visuals.rows.len(), 33);
    assert_eq!(visuals.assets.len(), 32);
    assert_eq!(visuals.assets.last().unwrap().row.key, key(32));
}
