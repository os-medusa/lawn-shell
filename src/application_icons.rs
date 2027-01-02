// SPDX-License-Identifier: GPL-3.0-only
//! Shared verified display-icon references. The current catalog is the only
//! source of app/alias identity; Toolkit owns actual theme/cache/rendering.
//! Never resolve an arbitrary Row.icon, path, URI or guessed application ID.
use crate::application_catalog::Record;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
const MAX_NAME: usize = 128;
const MAX_LOOKUPS: usize = 4096;
const MAX_SIZE: u32 = 192;

fn theme_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty()
        || b.len() > MAX_NAME
        || !b[0].is_ascii_alphanumeric()
        || !b
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b'-'))
        || name.contains("..")
        || name.ends_with('.')
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    ![
        ".png", ".svg", ".svgz", ".jpeg", ".jpg", ".bmp", ".ico", ".icns", ".webp", ".gif", ".xpm",
        ".avif", ".tiff",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}
#[derive(Debug, Eq, PartialEq)]
pub struct IconRef {
    generation: u64,
    entry_id: String,
    theme_name: String,
}
impl IconRef {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn entry_id(&self) -> &str {
        &self.entry_id
    }
    pub fn theme_name(&self) -> &str {
        &self.theme_name
    }
}
/// One shared Arc-owned icon record per verified current catalog entry,
/// indexed by exact Launcher ID and explicit Dock alias only.
#[derive(Debug, Default)]
pub struct DisplayIcons {
    generation: u64,
    launcher: BTreeMap<String, Arc<IconRef>>,
    dock: BTreeMap<String, Arc<IconRef>>,
}
impl DisplayIcons {
    pub(crate) fn from_records(generation: u64, rows: &[Record]) -> Self {
        let mut result = Self {
            generation,
            ..Self::default()
        };
        if generation == 0 {
            return result;
        }
        for r in rows {
            if !theme_name(&r.app.icon) {
                continue;
            }
            let icon = Arc::new(IconRef {
                generation,
                entry_id: r.app.id.clone(),
                theme_name: r.app.icon.clone(),
            });
            if r.launcher_visible {
                result.launcher.insert(r.app.id.clone(), icon.clone());
            }
            if let Some(alias) = &r.dock_id {
                result.dock.insert(alias.clone(), icon);
            }
        }
        result
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Require the current view's exact catalog generation and matching row
    /// metadata. No lookup of a caller-supplied theme name on its own.
    pub fn launcher(&self, generation: u64, id: &str, row_icon: &str) -> Option<&IconRef> {
        if generation == 0 || generation != self.generation {
            return None;
        }
        self.launcher
            .get(id)
            .filter(|icon| icon.theme_name == row_icon)
            .map(Arc::as_ref)
    }
    pub fn dock(&self, generation: u64, alias: &str) -> Option<&IconRef> {
        if generation == 0 || generation != self.generation {
            return None;
        }
        self.dock.get(alias).map(Arc::as_ref)
    }
}
/// Bound the actual Toolkit lookup key before entering its shared cache. One
/// App-global admission set is used by both Launcher/Dock, not a new image
/// loader or renderer. Unknown names/scale/theme/size get stock fallback.
#[derive(Default)]
pub struct LookupAdmission {
    seen: BTreeSet<(String, String, u32, u8)>,
}
impl LookupAdmission {
    pub fn admit(
        &mut self,
        icon: &IconRef,
        current: u64,
        theme: &str,
        size: u32,
        scale: f64,
    ) -> bool {
        if current == 0 || icon.generation != current {
            return false;
        }
        self.admit_name(icon.theme_name(), theme, size, scale)
    }
    fn admit_name(&mut self, name: &str, theme: &str, size: u32, scale: f64) -> bool {
        if !theme_name(name)
            || !theme_name(theme)
            || !(1..=MAX_SIZE).contains(&size)
            || !scale.is_finite()
            || !(0.25..=8.).contains(&scale)
        {
            return false;
        }
        let key = (theme.to_owned(), name.to_owned(), size, scale.ceil() as u8);
        if self.seen.contains(&key) {
            return true;
        }
        if self.seen.len() >= MAX_LOOKUPS {
            return false;
        }
        self.seen.insert(key);
        true
    }
}
#[cfg(feature = "gui")]
mod native {
    use super::{IconRef, LookupAdmission};
    use crate::panel::tray_view::TrayThemeRef;
    use gpui::{AnyElement, App, ImageSource, Window};
    use lawn_toolkit::ui::{
        icon::{Icon, ThemeIcon, theme_icon_path, theme_icon_resolution},
        icon_loader,
        theme::Theme,
    };
    use std::cell::RefCell;
    #[derive(Default)]
    struct SharedAdmission(RefCell<LookupAdmission>);
    impl gpui::Global for SharedAdmission {}
    pub fn init(cx: &mut App) {
        if !cx.has_global::<SharedAdmission>() {
            cx.set_global(SharedAdmission::default());
        }
    }
    fn lookup_theme(name: &str, size: u32, window: &mut Window, cx: &App) -> Option<AnyElement> {
        let admission = cx.try_global::<SharedAdmission>()?;
        let theme = Theme::current(cx);
        let scale = f64::from(window.scale_factor());
        if admission
            .0
            .borrow_mut()
            .admit_name(name, &theme.icon_theme, size, scale)
            && theme_icon_path(&theme.icon_theme, name, size as i32, scale).is_some()
        {
            return Some(ThemeIcon::new(name, f64::from(size)).element(window, cx));
        }
        None
    }
    /// No real theme lookup without the current verified catalog reference.
    pub fn element(
        icon: Option<&IconRef>,
        generation: u64,
        size: u32,
        fallback: &str,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let size = size.clamp(1, 192);
        if let Some(icon) = icon.filter(|icon| generation != 0 && icon.generation == generation)
            && let Some(element) = lookup_theme(icon.theme_name(), size, window, cx)
        {
            return element;
        }
        Icon::new(fallback, f64::from(size)).element(cx)
    }
    // Reuse the source Dock's provider raster at its nominal raster size,
    // separately from the interpolated bounds. The same shared admission
    // set protects the provider path; no scanner or new cache owner.
    fn dock_resolution(
        name: &str,
        size: u32,
        window: &Window,
        cx: &App,
    ) -> Option<lawn_toolkit::ui::icon_theme_lookup::Resolved> {
        let admission = cx.try_global::<SharedAdmission>()?;
        let theme = Theme::current(cx);
        let scale = f64::from(window.scale_factor());
        if !admission
            .0
            .borrow_mut()
            .admit_name(name, &theme.icon_theme, size, scale)
        {
            return None;
        }
        theme_icon_resolution(&theme.icon_theme, name, size as i32, scale)
    }
    pub(crate) fn dock_artwork(
        icon: &IconRef,
        generation: u64,
        size: u32,
        window: &Window,
        cx: &App,
    ) -> Option<ImageSource> {
        if generation == 0 || generation != icon.generation {
            return None;
        }
        let first = dock_resolution(icon.theme_name(), size, window, cx);
        // The legacy artwork's static fallback is tried by Toolkit's
        // provider even if the primary file resolves but decoding fails.
        let fallback = dock_resolution("application-x-desktop", size, window, cx);
        let pixels = (f64::from(size) * f64::from(window.scale_factor()))
            .round()
            .clamp(1., 1024.) as u32;
        icon_loader::provider_source(first, fallback, pixels)
    }
    // Exactly the standalone Dock's static theme names. Without an
    // observation of the Trash service, only its neutral fallback applies.
    fn dock_trash_names(full: Option<bool>) -> (&'static str, Option<&'static str>) {
        match full {
            Some(true) => ("user-trash-full", Some("user-trash")),
            Some(false) => ("user-trash-empty", Some("user-trash")),
            None => ("user-trash", None),
        }
    }
    fn dock_trash_source(
        full: Option<bool>,
        size: u32,
        window: &Window,
        cx: &App,
    ) -> Option<ImageSource> {
        let (name, fallback) = dock_trash_names(full);
        let first = dock_resolution(name, size, window, cx);
        let fallback = fallback.and_then(|name| dock_resolution(name, size, window, cx));
        let pixels = (f64::from(size) * f64::from(window.scale_factor()))
            .round()
            .clamp(1., 1024.) as u32;
        icon_loader::provider_source(first, fallback, pixels)
    }
    /// Only the static source Dock trash roles; caller supplies no name.
    pub(crate) fn dock_trash_artwork(
        full: bool,
        size: u32,
        window: &Window,
        cx: &App,
    ) -> Option<ImageSource> {
        dock_trash_source(Some(full), size, window, cx)
    }
    pub(crate) fn dock_trash_unknown_artwork(
        size: u32,
        window: &Window,
        cx: &App,
    ) -> Option<ImageSource> {
        dock_trash_source(None, size, window, cx)
    }
    #[test]
    fn unavailable_trash_uses_original_neutral_artwork_only() {
        assert_eq!(dock_trash_names(None), ("user-trash", None));
        assert_eq!(
            dock_trash_names(Some(true)),
            ("user-trash-full", Some("user-trash"))
        );
        assert_eq!(
            dock_trash_names(Some(false)),
            ("user-trash-empty", Some("user-trash"))
        );
    }
    /// Exact frame-bound SNI name uses the same strict syntax and App-wide
    /// bounded lookup set as Launcher/Dock. No path, URI or raw public entry.
    pub(crate) fn tray_element(
        reference: TrayThemeRef<'_>,
        size: u32,
        window: &mut Window,
        cx: &App,
    ) -> Option<AnyElement> {
        lookup_theme(reference.name(), size, window, cx)
    }
}
#[cfg(feature = "gui")]
pub(crate) use native::{
    dock_artwork, dock_trash_artwork, dock_trash_unknown_artwork, tray_element,
};
#[cfg(feature = "gui")]
pub use native::{element, init};
#[cfg(test)]
#[path = "application_icons_tests.rs"]
mod tests;
