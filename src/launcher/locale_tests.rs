use super::*;
use crate::{
    application_catalog::{Record, Stamp},
    launcher::{
        launch::{ContextPin, EntryKind, ViewPin},
        model::{App, Layout},
    },
};
fn app(id: &str, name: &str) -> App {
    App {
        id: id.into(),
        name: name.into(),
        categories: vec!["Utility".into()],
        ..Default::default()
    }
}
fn record(id: &str, name: &str) -> Record {
    Record {
        app: app(id, name),
        kind: EntryKind::Desktop,
        launcher_visible: true,
        dock_id: None,
        notification: None,
    }
}
#[test]
fn source_icu_simple_fold_not_lowercase_expansion_or_full_casefold() {
    let loc = LauncherLocale::new("C");
    assert!(!loc.contains("İstanbul", "i"));
    assert!(!loc.contains("Straße", "SS"));
    assert!(loc.contains("Σ", "ς"));
    assert!(loc.contains("ſ", "s"));
    let mut model = Model::new(Layout::default());
    model.reconcile(vec![app("dot", "İstanbul"), app("plain", "India")]);
    model.set_query("i");
    assert_eq!(
        model
            .visible_rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["plain"]
    );
    assert_eq!(
        loc.rows(&model)
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["plain"]
    );
}
#[test]
fn exact_toolkit_c_collation_first_scan_category_and_existing_order() {
    let loc = LauncherLocale::new("C");
    assert_eq!(loc.compare("Z", "a"), Ordering::Less);
    let mut c = Catalog::default();
    assert!(c.begin(1));
    assert!(c.replace(
        Stamp {
            owner: 1,
            revision: 1
        },
        vec![record("lower", "a"), record("upper", "Z")]
    ));
    let mut launcher = Launcher::new(Layout::default());
    assert!(loc.apply_catalog(&c, &mut launcher));
    assert_eq!(
        launcher
            .model()
            .visible_rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["upper", "lower"]
    );
    assert!(c.replace(
        Stamp {
            owner: 1,
            revision: 2
        },
        vec![
            record("lower", "a"),
            record("new-z", "Y"),
            record("upper", "Z"),
            record("new-a", "A")
        ]
    ));
    assert!(loc.apply_catalog(&c, &mut launcher));
    // Existing personal order stays; newly found entries append in source
    // registry order, not a second locale sort.
    assert_eq!(
        launcher
            .model()
            .visible_rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["upper", "lower", "new-z", "new-a"]
    );
    launcher.edit(|m| m.select_category("Utility"));
    assert_eq!(
        loc.rows(launcher.model())
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["new-a", "new-z", "upper", "lower"]
    );
}
#[test]
fn explicit_locale_apply_same_generation_gate_and_catalog_loss() {
    let loc = LauncherLocale::new("sv_SE");
    let mut c = Catalog::default();
    let mut launcher = Launcher::new(Layout::default());
    let context = ContextPin {
        authority: 1,
        session: 1,
        output: 1,
    };
    assert!(launcher.observe_context(1, Some(context)));
    assert!(c.begin(1));
    assert!(c.replace(
        Stamp {
            owner: 1,
            revision: 1
        },
        vec![record("z", "Z"), record("aa", "Å")]
    ));
    assert!(loc.apply_catalog(&c, &mut launcher));
    assert_eq!(
        launcher
            .model()
            .ordered_rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["z", "aa"]
    );
    let pin = ViewPin {
        context,
        context_revision: 1,
        catalog: c.generation(),
        frame: 1,
    };
    assert!(launcher.presented(pin, vec!["z".into()]));
    assert!(!loc.apply_catalog(&c, &mut launcher));
    assert!(c.invalidate(Stamp {
        owner: 1,
        revision: 2
    }));
    assert!(loc.apply_catalog(&c, &mut launcher));
    assert!(launcher.request_launch(pin, "z").is_none());
}
