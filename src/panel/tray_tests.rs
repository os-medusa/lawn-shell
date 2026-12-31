use super::*;
use crate::panel::model::{
    Intent, Observation as PanelObservation, Operation, PanelModel, Session, TrayKey,
};
fn key(n: u64) -> TrayKey {
    TrayKey {
        service_epoch: 1,
        binding: n,
    }
}
fn item(n: u64, status: &str) -> Observation<'_> {
    Observation {
        key: key(n),
        title: "",
        id: "App",
        status,
        icon_name: "regular",
        attention_icon_name: "attention",
        icons: &[],
        attention_icons: &[],
    }
}
#[test]
fn passive_or_unknown_not_presented_and_current_intent_revoked() {
    let mut panel = PanelModel::default();
    let session = Session {
        connection: 1,
        generation: 1,
    };
    assert!(panel.begin(session));
    let make = |items: &[Observation<'_>]| PanelObservation {
        menu: None,
        statuses: vec![],
        tray: project(items).unwrap().into_iter().map(|p| p.row).collect(),
        clock: None,
        control_center: false,
        user_menu: false,
    };
    assert!(panel.observe(
        session,
        1,
        make(&[item(1, "Active"), item(2, "NeedsAttention")])
    ));
    let first = panel.project().unwrap();
    assert_eq!(
        first
            .observation
            .tray
            .iter()
            .map(|r| r.key)
            .collect::<Vec<_>>(),
        vec![key(1), key(2)]
    );
    let old = Intent {
        stamp: first.stamp,
        operation: Operation::Tray(key(1)),
    };
    assert!(panel.current_proposal(&old));
    assert!(panel.observe(
        session,
        2,
        make(&[
            item(1, "Passive"),
            item(2, "NeedsAttention"),
            item(3, "active")
        ])
    ));
    let second = panel.project().unwrap();
    assert_eq!(second.observation.tray.len(), 1);
    assert_eq!(second.observation.tray[0].key, key(2));
    assert!(!panel.current_proposal(&old));
    assert!(!panel.current_proposal(&Intent {
        stamp: second.stamp,
        operation: Operation::Tray(key(1))
    }));
}
#[test]
fn actual_attention_fallback_and_exact_network_argb() {
    let bad = [RawPixmap {
        width: 1,
        height: 1,
        argb: &[1, 2, 3],
    }];
    let normal = [RawPixmap {
        width: 1,
        height: 1,
        argb: &[128, 12, 34, 56],
    }];
    let attention = [RawPixmap {
        width: 1,
        height: 1,
        argb: &[255, 9, 8, 7],
    }];
    let mut v = item(1, "NeedsAttention");
    v.icons = &normal;
    v.attention_icons = &attention;
    let r = project(&[v]).unwrap().pop().unwrap();
    assert_eq!(r.status, Status::NeedsAttention);
    assert_eq!(r.icon_name.as_deref(), Some("attention"));
    assert_eq!(r.row.name, "App");
    assert_eq!(r.pixmap.unwrap().rgba, [9, 8, 7, 255]);
    let mut v = item(1, "NeedsAttention");
    v.attention_icon_name = "";
    v.icons = &normal;
    v.attention_icons = &bad;
    let r = project(&[v]).unwrap().pop().unwrap();
    assert_eq!(r.icon_name.as_deref(), Some("regular"));
    assert_eq!(r.pixmap.unwrap().rgba, [12, 34, 56, 128]);
    let mut v = item(1, "Active");
    v.icons = &normal;
    v.attention_icons = &attention;
    v.title = "Title";
    let r = project(&[v]).unwrap().pop().unwrap();
    assert_eq!(r.row.name, "Title");
    assert_eq!(r.pixmap.unwrap().rgba, [12, 34, 56, 128]);
}
#[test]
fn nearest_thirty_two_then_smallest_area_and_exact_size() {
    let x = vec![0u8; 32 * 32 * 4];
    let y = vec![1u8; 32 * 16 * 4];
    let z = vec![2u8; 33 * 4 * 4];
    let icons = [
        RawPixmap {
            width: 32,
            height: 32,
            argb: &x,
        },
        RawPixmap {
            width: 33,
            height: 4,
            argb: &z,
        },
        RawPixmap {
            width: 32,
            height: 16,
            argb: &y,
        },
        RawPixmap {
            width: 32,
            height: 1,
            argb: &[9; 129],
        },
    ];
    let mut v = item(1, "Active");
    v.icons = &icons;
    let p = project(&[v]).unwrap().pop().unwrap().pixmap.unwrap();
    assert_eq!((p.width, p.height), (32, 16));
    assert_eq!(p.rgba[0], 1);
}
#[test]
fn malformed_identity_duplicate_and_capacity_fail_closed_no_path_icon() {
    assert_eq!(
        project(&[item(1, "Active"), item(1, "Passive")]),
        Err(ProjectionError::DuplicateOrInvalidKey)
    );
    assert_eq!(
        project(&[item(0, "Active")]),
        Err(ProjectionError::DuplicateOrInvalidKey)
    );
    let mut v = item(1, "Active");
    v.icon_name = "/tmp/icon.svg";
    v.title = "unsafe\n";
    assert!(project(&[v]).unwrap().is_empty());
    let mut v = item(1, "NeedsAttention");
    v.attention_icon_name = "../other";
    v.icon_name = "safe-symbolic";
    assert_eq!(
        project(&[v]).unwrap()[0].icon_name.as_deref(),
        Some("safe-symbolic")
    );
    let oversized = vec![
        RawPixmap {
            width: 1,
            height: 1,
            argb: &[0; 4]
        };
        17
    ];
    let mut v = item(1, "Active");
    v.icons = &oversized;
    assert_eq!(project(&[v]), Err(ProjectionError::Capacity));
    let huge = vec![0u8; 1024 * 1024 + 1];
    let excessive = vec![
        RawPixmap {
            width: 512,
            height: 512,
            argb: &huge
        };
        4
    ];
    let mut v = item(1, "Active");
    v.icons = &excessive;
    assert_eq!(project(&[v]), Err(ProjectionError::Capacity));
}

#[test]
fn whole_snapshot_cap_applies_even_if_rows_are_passive_or_malformed() {
    let bytes = vec![0; MAX_SIDE * MAX_SIDE * 4];
    let images = [RawPixmap {
        width: 512,
        height: 512,
        argb: &bytes,
    }; 4];
    let items: Vec<_> = (1..=5)
        .map(|n| {
            let mut v = item(n, "Passive");
            v.icons = &images;
            v
        })
        .collect();
    assert_eq!(project(&items), Err(ProjectionError::Capacity));
    let keys = (1..=MAX_TRAY as u64 + 1)
        .map(|n| item(n, "Passive"))
        .collect::<Vec<_>>();
    assert_eq!(project(&keys), Err(ProjectionError::Capacity));
}
