// SPDX-License-Identifier: GPL-3.0-only
//! Read-only projection of the explicit Lawn Dock TOML document. Format from
//! lawn-dock 57472a4 (preferences.rs and Pins::load), c4d265c (config_path).
//! Production supplies explicit XDG roots for one read-only snapshot. No
//! migration, default pin seeding, writes or material/visibility authority.
use super::{
    model::{MAX_PINS, app_id},
    presentation::{Direction, DockOptions, DockStyle, Visibility},
};
use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};
use toml::Table;

const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
const CONFIG_FILE: &str = "ru.medusium.lawn.Dock.toml";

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
/// Retained exact source spelling and order. Legacy app and Bundle paths
/// remain inert; this snapshot never opens them or infers installed identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Pin {
    Desktop(String),
    LegacyApp(String),
    Bundle(String),
}
impl Pin {
    pub fn id(&self) -> &str {
        match self {
            Self::Desktop(id) | Self::LegacyApp(id) | Self::Bundle(id) => id,
        }
    }
    fn parse(id: &str) -> Option<Self> {
        if id.is_empty() || id.contains(['\n', '\r', '\0']) {
            return None;
        }
        let path = Path::new(id);
        if path.is_absolute() {
            if !path
                .components()
                .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
            {
                return None;
            }
            return match path.extension()?.to_str()? {
                "app" => Some(Self::LegacyApp(id.to_owned())),
                "bundle" => Some(Self::Bundle(id.to_owned())),
                _ => None,
            };
        }
        (id.ends_with(".desktop") && !id.contains(['/', '\\']))
            .then(|| Self::Desktop(id.to_owned()))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinSource {
    /// The current array, even explicitly empty, wins over the legacy list.
    Current,
    Legacy,
    /// Neither pin source exists; never seed or rewrite either file here.
    Absent,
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
    retained: Vec<Pin>,
    pin_source: PinSource,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsError {
    TooLarge,
    MalformedDocument,
    MissingPins,
    InvalidPins,
    /// The explicit strict parser rejects unsupported aliases. Production
    /// loading retains valid legacy pins inertly rather than dropping them.
    UnsupportedPin,
    MissingConfigRoot,
    Read,
    NotRegular,
    InvalidPreference(&'static str),
}
/// Same explicit XDG_CONFIG_HOME/HOME precedence as standalone Dock.
/// No environment or file lookup is used to discover a different owner.
pub fn config_path(
    config_home: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, SettingsError> {
    config_home
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(".config")))
        .map(|p| p.join("medusium").join(CONFIG_FILE))
        .ok_or(SettingsError::MissingConfigRoot)
}
fn read_optional(path: &Path) -> Result<Option<String>, SettingsError> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SettingsError::Read),
    };
    if !file.metadata().map_err(|_| SettingsError::Read)?.is_file() {
        return Err(SettingsError::NotRegular);
    }
    let mut bytes = Vec::new();
    file.take((MAX_DOCUMENT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| SettingsError::Read)?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(SettingsError::TooLarge);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| SettingsError::MalformedDocument)
}
fn parse_document(document: &str) -> Result<Table, SettingsError> {
    if document.len() > MAX_DOCUMENT_BYTES {
        return Err(SettingsError::TooLarge);
    }
    document
        .parse()
        .map_err(|_| SettingsError::MalformedDocument)
}
fn current_values(root: &Table) -> Result<Option<Vec<&str>>, SettingsError> {
    let Some(raw) = root.get("pinned") else {
        return Ok(None);
    };
    let values = raw.as_array().ok_or(SettingsError::InvalidPins)?;
    values
        .iter()
        .map(|value| value.as_str().ok_or(SettingsError::InvalidPins))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}
impl DockSettings {
    /// Existing explicit detached parser: complete, supported pinned array
    /// only. Its previous strict behavior and preference parser remain intact.
    pub fn parse(document: &str) -> Result<Self, SettingsError> {
        let root = parse_document(document)?;
        let values = current_values(&root)?.ok_or(SettingsError::MissingPins)?;
        if values.len() > MAX_PINS {
            return Err(SettingsError::InvalidPins);
        }
        Self::from_document(&root, values, PinSource::Current, true)
    }
    /// Production's bounded read-only config snapshot. Never rewrite unknown
    /// TOML keys/comments or legacy files, acquire a writer lock, or seed pins.
    /// A live standalone writer is not an ownership handoff.
    pub fn load(config_home: Option<&Path>, home: Option<&Path>) -> Result<Self, SettingsError> {
        let path = config_path(config_home, home)?;
        let root = match read_optional(&path)? {
            Some(document) => parse_document(&document)?,
            None => Table::new(),
        };
        if let Some(values) = current_values(&root)? {
            return Self::from_document(&root, values, PinSource::Current, false);
        }
        let legacy = path
            .parent()
            .and_then(Path::parent)
            .ok_or(SettingsError::MissingConfigRoot)?
            .join("lawn-dock")
            .join("pins");
        match read_optional(&legacy)? {
            Some(data) => Self::from_document(&root, data.lines(), PinSource::Legacy, false),
            None => Self::from_document(&root, std::iter::empty(), PinSource::Absent, false),
        }
    }
    fn from_document<'a>(
        root: &Table,
        values: impl IntoIterator<Item = &'a str>,
        source: PinSource,
        strict: bool,
    ) -> Result<Self, SettingsError> {
        // One parser and active projection. Standalone Pins::load keeps the
        // first exact spelling in persisted order; historical plain-text
        // legacy list skips bad lines, but current TOML remains strict.
        let mut unique = BTreeSet::new();
        let mut pins = Vec::new();
        let mut retained = Vec::new();
        for id in values {
            if strict && !app_id(id) {
                return Err(SettingsError::UnsupportedPin);
            }
            let Some(pin) = Pin::parse(id) else {
                if source == PinSource::Legacy {
                    continue;
                }
                return Err(SettingsError::InvalidPins);
            };
            if !unique.insert(id) {
                continue;
            }
            if let Pin::Desktop(id) = &pin
                && app_id(id)
            {
                pins.push(id.clone());
            }
            retained.push(pin);
        }
        if pins.len() > MAX_PINS {
            return Err(SettingsError::InvalidPins);
        }
        let mut settings = Self {
            options: DockOptions::default(),
            overview: OverviewBehavior::KeepVisible,
            material: MaterialPreset::Glass,
            glass_tint: 0.5,
            minimized_area: true,
            pins,
            retained,
            pin_source: source,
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
    /// Only supported exact keys for the existing Dock model, not proof of
    /// installed applications. The one shared catalog resolves separately.
    pub fn pins(&self) -> &[String] {
        &self.pins
    }
    pub fn retained_pins(&self) -> &[Pin] {
        &self.retained
    }
    pub fn unsupported_pin_count(&self) -> usize {
        self.retained.len() - self.pins.len()
    }
    pub fn pin_source(&self) -> PinSource {
        self.pin_source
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
