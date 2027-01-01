// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::panel::{
    model::{Intent, Operation, TrayKey},
    tray::{self, RawPixmap},
};
const SESSION: Session = Session {
    connection: 7,
    generation: 1,
};
fn key(n: u64) -> TrayKey {
    TrayKey {
        service_epoch: 1,
        binding: n,
    }
}
fn rows(n: u64) -> Vec<Presented> {
    tray::project(&[tray::Observation {
        key: key(n),
        title: "Fixture",
        id: "fixture",
        status: "Active",
        icon_name: "",
        attention_icon_name: "",
        icons: &[RawPixmap {
            width: 1,
            height: 1,
            argb: &[255, 2, 4, 6],
        }],
        attention_icons: &[],
    }])
    .unwrap()
}

#[test]
fn newer_host_snapshot_retains_only_the_observed_tray_and_ignores_stale_results() {
    let mut panel = PanelSnapshot::default();
    assert!(panel.model().project().is_none());
    assert!(panel.begin(SESSION));
    assert_eq!(
        panel.publish(SESSION, 3, PanelFacts::default(), Some(rows(1))),
        Update::Observed
    );
    let first = panel.model().project().unwrap();
    assert_eq!(first.observation.tray[0].key, key(1));
    assert_eq!(
        panel.publish(SESSION, 2, PanelFacts::default(), Some(rows(9))),
        Update::Stale
    );
    assert_eq!(panel.model().project().unwrap(), first);
    assert_eq!(
        panel.observe(
            SESSION,
            4,
            PanelFacts {
                clock: Some("12:00".into()),
                ..Default::default()
            }
        ),
        Update::Observed
    );
    let second = panel.model().project().unwrap();
    assert_eq!(second.observation.tray[0].key, key(1));
    assert!(!panel.model().current_proposal(&Intent {
        stamp: first.stamp,
        operation: Operation::Tray(key(1))
    }));
    // Accepted current source hint withdraws all old local observations before
    // the replacement can be displayed; cannot at same revision reactivate.
    panel.invalidate_tray();
    assert!(panel.model().project().is_none());
    assert_eq!(
        panel.publish(SESSION, 4, PanelFacts::default(), Some(rows(9))),
        Update::Stale
    );
    assert_eq!(
        panel.observe(SESSION, 5, PanelFacts::default()),
        Update::Observed
    );
    assert!(panel.model().project().unwrap().observation.tray.is_empty());
    let next = Session {
        generation: 2,
        ..SESSION
    };
    assert!(panel.begin(next));
    assert!(!panel.withdraw(SESSION));
    assert_eq!(
        panel.publish(SESSION, 100, PanelFacts::default(), Some(rows(1))),
        Update::Stale
    );
    panel.stop();
    assert!(panel.model().project().is_none());
    assert!(!panel.begin(Session {
        generation: 3,
        ..SESSION
    }));
}

#[cfg(feature = "ui-tests")]
use gpui::{Context, IntoElement, Modifiers, Render, Window, point};
#[cfg(feature = "ui-tests")]
use std::{cell::RefCell, rc::Rc};
#[cfg(feature = "ui-tests")]
struct Fixture {
    owner: Rc<RefCell<PanelSnapshot>>,
    rendered: super::super::model::Projection,
    pin: FramePin,
    sink: Rc<RefCell<Vec<Intent>>>,
}
#[cfg(feature = "ui-tests")]
impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sink = self.sink.clone();
        super::super::view::strip_with_tray(
            &self.rendered,
            self.pin,
            self.owner.borrow().visuals(),
            Rc::new(move |intent, _| sink.borrow_mut().push(intent)),
            window,
            cx,
        )
    }
}

#[cfg(feature = "ui-tests")]
#[gpui::test]
fn accepted_owner_loss_retires_bound_pixels_and_previously_rendered_buttons(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(lawn_toolkit::ui::init);
    let owner = Rc::new(RefCell::new(PanelSnapshot::default()));
    let pin = {
        let mut p = owner.borrow_mut();
        assert!(p.begin(SESSION));
        assert_eq!(
            p.publish(SESSION, 1, PanelFacts::default(), Some(rows(1))),
            Update::Observed
        );
        let pin = FramePin {
            stamp: p.model().project().unwrap().stamp,
            serial: 11,
        };
        assert!(p.bind_tray_frame(pin));
        pin
    };
    let rendered = owner.borrow().model().project().unwrap();
    let sink = Rc::new(RefCell::new(vec![]));
    let state = owner.clone();
    let out = sink.clone();
    let (host, visual) = cx.add_window_view(move |_, _| Fixture {
        owner: state,
        rendered,
        pin,
        sink: out,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let button = visual.debug_bounds("panel-tray-1-1").unwrap();
    let click = point(
        button.left() + button.size.width / 2.,
        button.top() + button.size.height / 2.,
    );
    visual.simulate_click(click, Modifiers::default());
    assert_eq!(sink.borrow().len(), 1);
    // Exercise the same cut used by the accepted source-owner change path.
    owner.borrow_mut().invalidate_tray();
    visual.simulate_click(click, Modifiers::default());
    assert_eq!(
        sink.borrow().len(),
        1,
        "previously drawn control was not revoked"
    );
    visual.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(visual.debug_bounds("panel-tray-1-1").is_none());
    assert!(!owner.borrow_mut().bind_tray_frame(pin));
    assert_eq!(
        owner
            .borrow_mut()
            .publish(SESSION, 2, PanelFacts::default(), Some(rows(2))),
        Update::Observed
    );
    let second = FramePin {
        stamp: owner.borrow().model().project().unwrap().stamp,
        serial: 12,
    };
    assert!(owner.borrow_mut().bind_tray_frame(second));
    assert!(
        !owner
            .borrow_mut()
            .bind_tray_frame(FramePin { serial: 13, ..pin })
    );
    assert!(!owner.borrow_mut().retire_tray_frame(pin));
    assert!(owner.borrow_mut().retire_tray_frame(second));
}

#[test]
fn tray_cut_preserves_only_the_independently_confirmed_menu() {
    use super::super::model::{Menu, MenuItem};
    let menu = Menu {
        owner: 17,
        revision: 3,
        title: "Editor".into(),
        complete: true,
        rows: vec![MenuItem {
            id: 1,
            parent: 0,
            position: 0,
            label: "Open".into(),
            visible: true,
            enabled: true,
            separator: false,
            submenu: false,
        }],
    };
    let mut owner = PanelSnapshot::default();
    assert!(owner.begin(SESSION));
    let facts = || PanelFacts {
        menu: Some(menu.clone()),
        ..Default::default()
    };
    assert_eq!(
        owner.publish(SESSION, 1, facts(), Some(rows(1))),
        Update::Observed
    );
    let before = owner.model().project().unwrap();
    let intent = Intent {
        stamp: before.stamp,
        operation: Operation::Menu {
            owner: 17,
            revision: 3,
            id: 1,
            submenu: false,
        },
    };
    assert!(owner.model().current_proposal(&intent));
    owner.invalidate_tray();
    owner.invalidate_tray();
    assert!(owner.model().project().is_none());
    assert!(!owner.model().current_proposal(&intent));
    assert_eq!(owner.observe(SESSION, 1, facts()), Update::Stale);
    assert_eq!(owner.observe(SESSION, 2, facts()), Update::Observed);
    let current = owner.model().project().unwrap();
    assert_eq!(current.observation.menu.as_ref(), Some(&menu));
    assert!(current.observation.tray.is_empty());
    assert!(!owner.model().current_proposal(&intent));
    assert_eq!(
        owner.observe(SESSION, 3, PanelFacts::default()),
        Update::Observed
    );
    owner.invalidate_tray();
    assert_eq!(owner.observe(SESSION, 4, facts()), Update::Rejected);
    assert!(owner.model().project().unwrap().observation.menu.is_none());
}

#[cfg(feature = "dbus-tests")]
#[test]
fn dropped_signals_and_transport_loss_withhold_the_exact_current_sample() {
    use super::super::tray_source::{TraySource, local_fixture};
    use futures_lite::future::block_on;
    block_on(async {
        let (_peer, bus) = local_fixture::pair().await;
        let mut owner = PanelSnapshot::default();
        owner.source = Some(TraySource::new(bus.clone()));
        assert!(owner.begin(SESSION));
        let signals = owner.subscribe(SESSION).unwrap().await.unwrap();
        let read = owner.read_tray(SESSION, &signals).unwrap();
        let sample = local_fixture::visual_sample(read, rows(1));
        assert_eq!(
            owner.finish_tray(SESSION, 1, PanelFacts::default(), &signals, sample),
            Update::Observed
        );
        let pin = FramePin {
            stamp: owner.model().project().unwrap().stamp,
            serial: 1,
        };
        assert_eq!(owner.model().project().unwrap().observation.tray.len(), 1);
        drop(signals);
        assert!(owner.model().project().is_none());
        assert!(!owner.bind_tray_frame(pin));
        assert_eq!(
            owner.observe(SESSION, 2, PanelFacts::default()),
            Update::Observed
        );
        assert!(owner.model().project().unwrap().observation.tray.is_empty());

        let signals = owner.subscribe(SESSION).unwrap().await.unwrap();
        let read = owner.read_tray(SESSION, &signals).unwrap();
        assert_eq!(
            owner.finish_tray(
                SESSION,
                3,
                PanelFacts::default(),
                &signals,
                local_fixture::visual_sample(read, rows(2))
            ),
            Update::Observed
        );
        let pin = FramePin {
            stamp: owner.model().project().unwrap().stamp,
            serial: 2,
        };
        bus.close().await.unwrap();
        assert!(owner.model().project().is_none());
        assert!(!owner.bind_tray_frame(pin));
        assert_eq!(
            owner.observe(SESSION, 4, PanelFacts::default()),
            Update::Observed
        );
        assert!(owner.model().project().unwrap().observation.tray.is_empty());
    });
}

#[cfg(all(feature = "ui-tests", feature = "dbus-tests"))]
#[gpui::test]
fn dropping_the_real_subscriber_fences_previously_drawn_tray_controls(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::tray_source::{TraySource, local_fixture};
    use futures_lite::future::block_on;
    cx.update(lawn_toolkit::ui::init);
    let (_peer, bus) = block_on(local_fixture::pair());
    let mut panel = PanelSnapshot::default();
    panel.source = Some(TraySource::new(bus));
    assert!(panel.begin(SESSION));
    let signals = block_on(panel.subscribe(SESSION).unwrap()).unwrap();
    let read = panel.read_tray(SESSION, &signals).unwrap();
    assert_eq!(
        panel.finish_tray(
            SESSION,
            1,
            PanelFacts::default(),
            &signals,
            local_fixture::visual_sample(read, rows(1))
        ),
        Update::Observed
    );
    let rendered = panel.model().project().unwrap();
    let pin = FramePin {
        stamp: rendered.stamp,
        serial: 1,
    };
    assert!(panel.bind_tray_frame(pin));
    let owner = Rc::new(RefCell::new(panel));
    let sink = Rc::new(RefCell::new(vec![]));
    let state = owner.clone();
    let out = sink.clone();
    let (host, visual) = cx.add_window_view(move |_, _| Fixture {
        owner: state,
        rendered,
        pin,
        sink: out,
    });
    visual.update(|w, cx| w.draw(cx).clear(cx));
    let button = visual.debug_bounds("panel-tray-1-1").unwrap();
    let click = point(
        button.left() + button.size.width / 2.,
        button.top() + button.size.height / 2.,
    );
    visual.simulate_click(click, Modifiers::default());
    assert_eq!(sink.borrow().len(), 1);
    // No explicit model cut: loss of the actual resolved subscriber alone
    // retires the weak frame guard and every prior callback from this row.
    drop(signals);
    assert!(owner.borrow().model().project().is_none());
    visual.simulate_click(click, Modifiers::default());
    assert_eq!(sink.borrow().len(), 1);
    visual.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
    visual.update(|w, cx| w.draw(cx).clear(cx));
    assert!(visual.debug_bounds("panel-tray-1-1").is_none());
    assert!(!owner.borrow_mut().bind_tray_frame(pin));
}
