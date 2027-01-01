// SPDX-License-Identifier: GPL-3.0-only
//! Read-only projection of the explicit Lawn Dock TOML document. Format from
//! lawn-dock 57472a4 (preferences.rs and Pins::load). No paths, migration,
//! default pin seeding, writes or material/visibility authority here.
use super::{
    model::{MAX_PINS, app_id},
    presentation::{Direction, DockOptions, DockStyle, Visibility},
};
use std::collections::BTreeSet;
use toml::Table;

const MAX_DOCUMENT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OverviewBehavior {
    #[default]
    KeepVisible,
    Hide,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MaterialPreset {
    #[default]
    Glass,
    Frosted,
    Solid,
}
/// A complete effective settings snapshot. Private fields ensure invalid
/// settings cannot be constructed by callers. Material/overview are retained
/// for the future host; stock strip continues using its opaque fallback.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSettings {
    options: DockOptions,
    overview: OverviewBehavior,
    material: MaterialPreset,
    glass_tint: f64,
    minimized_area: bool,
    pins: Vec<String>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsError {
    TooLarge,
    MalformedDocument,
    MissingPins,
    InvalidPins,
    /// Standalone Dock supports path/package pins; shared Shell catalog has
    /// no canonical relation for them yet. Refuse this whole projection.
    UnsupportedPin,
    InvalidPreference(&'static str),
}
impl DockSettings {
    pub fn parse(document: &str) -> Result<Self, SettingsError> {
        if document.len() > MAX_DOCUMENT_BYTES {
            return Err(SettingsError::TooLarge);
        }
        let root: Table = document
            .parse()
            .map_err(|_| SettingsError::MalformedDocument)?;
        let raw = root.get("pinned").ok_or(SettingsError::MissingPins)?;
        let array = raw.as_array().ok_or(SettingsError::InvalidPins)?;
        if array.len() > MAX_PINS {
            return Err(SettingsError::InvalidPins);
        }
        // Standalone Pins::load keeps the first occurrence in persisted order.
        let mut unique = BTreeSet::new();
        let mut pins = Vec::new();
        for value in array {
            let id = value.as_str().ok_or(SettingsError::InvalidPins)?;
            if !app_id(id) {
                return Err(SettingsError::UnsupportedPin);
            }
            if unique.insert(id) {
                pins.push(id.to_owned());
            }
        }
        let mut settings = Self {
            options: DockOptions::default(),
            overview: OverviewBehavior::KeepVisible,
            material: MaterialPreset::Glass,
            glass_tint: 0.5,
            minimized_area: true,
            pins,
        };
        let Some(dock) = root.get("dock") else {
            return Ok(settings);
        };
        let dock = dock
            .as_table()
            .ok_or(SettingsError::InvalidPreference("dock"))?;
        let invalid = SettingsError::InvalidPreference;
        let integer = |key, lo, hi, default| {
            dock.get(key).map_or(Ok(default), |value| {
                value
                    .as_integer()
                    .filter(|n| (lo..=hi).contains(n))
                    .map(|n| n as i32)
                    .ok_or_else(|| invalid(key))
            })
        };
        settings.options.icon_size = integer("icon_size", 1, 128, settings.options.icon_size)?;
        settings.options.edge_margins =
            integer("edge_margins", 0, 128, settings.options.edge_margins)?;
        settings.options.magnified_icon_size = integer(
            "magnified_icon_size",
            0,
            128,
            settings.options.magnified_icon_size,
        )?;
        if let Some(value) = dock.get("direction") {
            settings.options.direction = match value.as_str() {
                Some("left") => Direction::Left,
                Some("bottom") => Direction::Bottom,
                Some("right") => Direction::Right,
                _ => return Err(invalid("direction")),
            };
        }
        if let Some(value) = dock.get("style") {
            settings.options.style = match value.as_str() {
                Some("floating") => DockStyle::Floating,
                Some("docked") => DockStyle::Docked,
                _ => return Err(invalid("style")),
            };
        }
        if let Some(value) = dock.get("visibility") {
            settings.options.visibility = match value.as_str() {
                Some("always-show") => Visibility::AlwaysShow,
                Some("always-hide") => Visibility::AlwaysHide,
                Some("intellihide") => Visibility::IntellHide,
                _ => return Err(invalid("visibility")),
            };
        }
        if let Some(value) = dock.get("overview") {
            settings.overview = match value.as_str() {
                Some("keep-visible") => OverviewBehavior::KeepVisible,
                Some("hide") => OverviewBehavior::Hide,
                _ => return Err(invalid("overview")),
            };
        }
        if let Some(value) = dock.get("material") {
            settings.material = match value.as_str() {
                Some("glass") => MaterialPreset::Glass,
                Some("frosted") => MaterialPreset::Frosted,
                Some("solid") => MaterialPreset::Solid,
                _ => return Err(invalid("material")),
            };
        }
        if let Some(value) = dock.get("glass_tint") {
            settings.glass_tint = value
                .as_float()
                .or_else(|| value.as_integer().map(|n| n as f64))
                .filter(|n| (0.0..=1.0).contains(n))
                .ok_or(invalid("glass_tint"))?;
        }
        if let Some(value) = dock.get("minimized_area") {
            settings.minimized_area = value.as_bool().ok_or(invalid("minimized_area"))?;
        }
        Ok(settings)
    }
    pub fn options(&self) -> DockOptions {
        self.options
    }
    pub fn overview(&self) -> OverviewBehavior {
        self.overview
    }
    pub fn material(&self) -> MaterialPreset {
        self.material
    }
    pub fn glass_tint(&self) -> f64 {
        self.glass_tint
    }
    pub fn minimized_area(&self) -> bool {
        self.minimized_area
    }
    pub fn pins(&self) -> &[String] {
        &self.pins
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_persisted_order_and_preferences() {
        let parsed = DockSettings::parse(
            r#"pinned = ["mail.desktop", "editor.desktop", "mail.desktop"]
[dock]
icon_size = 36
edge_margins = 5
magnified_icon_size = 72
direction = "left"
style = "docked"
visibility = "intellihide"
overview = "hide"
material = "frosted"
glass_tint = 0.25
minimized_area = false
"#,
        )
        .unwrap();
        assert_eq!(parsed.pins(), ["mail.desktop", "editor.desktop"]);
        assert_eq!(
            parsed.options(),
            DockOptions {
                icon_size: 36,
                edge_margins: 5,
                magnified_icon_size: 72,
                direction: Direction::Left,
                style: DockStyle::Docked,
                visibility: Visibility::IntellHide,
                radius_fraction: None
            }
        );
        assert_eq!(parsed.overview(), OverviewBehavior::Hide);
        assert_eq!(parsed.material(), MaterialPreset::Frosted);
        assert_eq!(parsed.glass_tint(), 0.25);
        assert!(!parsed.minimized_area());
    }
    #[test]
    fn absent_pins_are_not_a_default_or_empty_snapshot() {
        assert_eq!(
            DockSettings::parse("[dock]\nicon_size=36"),
            Err(SettingsError::MissingPins)
        );
        let empty = DockSettings::parse("pinned=[]").unwrap();
        assert!(empty.pins().is_empty());
        assert_eq!(empty.options(), DockOptions::default());
        assert!(empty.minimized_area());
    }
    #[test]
    fn reject_malformed_unsupported_or_over_budget_without_partial_data() {
        for bad in ["pinned=1", "pinned=[4]"] {
            assert_eq!(DockSettings::parse(bad), Err(SettingsError::InvalidPins));
        }
        assert_eq!(
            DockSettings::parse(r#"pinned=["ok.desktop", "/fixture/example.bundle"]"#),
            Err(SettingsError::UnsupportedPin)
        );
        assert_eq!(
            DockSettings::parse("pinned=[]\n[dock]\nicon_size=0"),
            Err(SettingsError::InvalidPreference("icon_size"))
        );
        assert_eq!(
            DockSettings::parse("pinned=[]\n[dock]\nglass_tint=nan"),
            Err(SettingsError::InvalidPreference("glass_tint"))
        );
        assert_eq!(
            DockSettings::parse(&"x".repeat(MAX_DOCUMENT_BYTES + 1)),
            Err(SettingsError::TooLarge)
        );
    }
}
