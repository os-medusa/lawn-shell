// SPDX-License-Identifier: BSD-3-Clause
// Original Lawn Launcher source (os-medusa/lawn-launcher 3c38bfe0fbce4ace05423070df918e8dc3c51b69).
// Copyright 2026 Reion Wong <reionwong@gmail.com>
// Terms: LICENSES/Cutefish-BSD-3-Clause.txt.
// Category glyphs/labels and registration are copied from src/ui.rs.
// Only the visibility and shared module boundary are adapted.

use lawn_toolkit::{base::i18n::tr, ui::icon::Icon};
use std::sync::Once;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CategoryGlyph {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    drawing: &'static str,
}
pub(super) const FAVORITE_GLYPH: CategoryGlyph = CategoryGlyph {
    id: "Favorites",
    label: "Favorites",
    drawing: r#"<path d="m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>"#,
};
const ALL_GLYPH: CategoryGlyph = CategoryGlyph {
    id: "All",
    label: "All applications",
    drawing: r#"<path d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z"/>"#,
};
const GROUPS: &[CategoryGlyph] = &[
    CategoryGlyph {
        id: "AudioVideo",
        label: "Multimedia",
        drawing: r#"<path d="M9 17V6l10-2v11M9 8l10-2"/><ellipse cx="6.5" cy="17" rx="2.5" ry="2"/><ellipse cx="16.5" cy="15" rx="2.5" ry="2"/>"#,
    },
    CategoryGlyph {
        id: "Development",
        label: "Development",
        drawing: r#"<path d="m7.5 7-5 5 5 5m9-10 5 5-5 5m-3-13-3 16"/>"#,
    },
    CategoryGlyph {
        id: "Education",
        label: "Education",
        drawing: r#"<path d="m2 9 10-5 10 5-10 5zM6 11v5q6 5 12 0v-5m3-1v7"/>"#,
    },
    CategoryGlyph {
        id: "Game",
        label: "Games",
        drawing: r#"<path d="M8 7h8q3 0 4 4l1 5q1 5-3 3l-4-3h-4l-4 3q-4 2-3-3l1-5q1-4 4-4zM6 11.5h4m-2-2v4m7-2h.15m2.5 2h.15"/>"#,
    },
    CategoryGlyph {
        id: "Graphics",
        label: "Graphics",
        drawing: r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m4 18 6-7 4 4 2-2 4 4"/><circle cx="16" cy="9" r="1"/>"#,
    },
    CategoryGlyph {
        id: "Network",
        label: "Internet",
        drawing: r#"<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>"#,
    },
    CategoryGlyph {
        id: "Office",
        label: "Office",
        drawing: r#"<path d="M6 3h8l4 4v14H6zM14 3v5h4M9 12h6m-6 4h6"/>"#,
    },
    CategoryGlyph {
        id: "Science",
        label: "Science",
        drawing: r#"<path d="M9 3h6m-5 0v6L4.2 18q-1.3 3 1.5 3h12.6q2.8 0 1.5-3L14 9V3M7 15h10"/>"#,
    },
    CategoryGlyph {
        id: "HealthFitness",
        label: "Health and fitness",
        drawing: r#"<path d="M12 20 4 12q-4-5 0-8 4-3 8 2 4-5 8-2 4 3 0 8zM7 11h3l1-2 2 5 1-3h3"/>"#,
    },
    CategoryGlyph {
        id: "Settings",
        label: "Settings",
        drawing: r#"<path d="M4 7h5m5 0h6M4 17h9m5 0h2"/><circle cx="11.5" cy="7" r="2.5"/><circle cx="15.5" cy="17" r="2.5"/>"#,
    },
    CategoryGlyph {
        id: "System",
        label: "System",
        drawing: r#"<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4m-7-10h4l2-3 2.5 6 2-3h3.5"/>"#,
    },
    CategoryGlyph {
        id: "Utility",
        label: "Utilities",
        drawing: r#"<path d="M20 4a5 5 0 0 1-6.4 6.6l-7.9 8q-2.6 2.5-4.1-.1-1-1.5.8-3.3l8.1-7.4A5 5 0 0 1 17 2.5l-3 3 2.7 2.1z"/>"#,
    },
    CategoryGlyph {
        id: "Other",
        label: "Other",
        drawing: r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7.5 12h.2m4.2 0h.2m4.2 0h.2"/>"#,
    },
];
pub(super) fn glyph_name(category: CategoryGlyph) -> String {
    format!("lawn-launcher-nav-{}", category.id)
}
pub(super) fn register_glyphs() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        for c in [FAVORITE_GLYPH, ALL_GLYPH]
            .into_iter()
            .chain(GROUPS.iter().copied())
        {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{}</g></svg>"#,
                c.drawing
            );
            Icon::register_glyph(glyph_name(c), svg.into_bytes());
        }
    });
}
pub(super) fn category_glyph(id: &str) -> CategoryGlyph {
    [FAVORITE_GLYPH, ALL_GLYPH]
        .into_iter()
        .chain(GROUPS.iter().copied())
        .find(|c| c.id == id)
        .unwrap_or(ALL_GLYPH)
}
pub(super) fn category_label(id: &str) -> String {
    tr(category_glyph(id).label)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::model::{ALL, CATEGORY_IDS, FAVORITES};

    #[test]
    fn original_glyphs_cover_the_real_model_categories() {
        assert_eq!(category_glyph(ALL).id, ALL);
        assert_eq!(category_glyph(FAVORITES).id, FAVORITES);
        for id in CATEGORY_IDS {
            let glyph = category_glyph(id);
            assert_eq!(glyph.id, id);
            assert!(!glyph.drawing.is_empty());
            assert_eq!(glyph_name(glyph), format!("lawn-launcher-nav-{id}"));
        }
        assert_eq!(category_glyph("AudioVideo").label, "Multimedia");
        assert_eq!(category_glyph("Network").label, "Internet");
        assert_eq!(category_glyph("Game").label, "Games");
        assert_eq!(category_glyph("Utility").label, "Utilities");
        assert_eq!(category_glyph("unknown").id, ALL);
    }
}
