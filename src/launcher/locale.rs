// SPDX-License-Identifier: GPL-3.0-only
//! Source-exact Launcher collation and simple-fold matcher.
//! lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b catalog.rs
//! uses Toolkit Locale.compare and ICU CaseMapper.simple_fold.
//! Caller supplies the explicit verified session locale; no environment read.
use super::launch::Launcher;
use super::model::{Model, Row, source_fold};
use crate::application_catalog::Catalog;
use lawn_toolkit::base::{collator::Collator, locale::Locale};
use std::cmp::Ordering;
pub struct LauncherLocale {
    collator: Collator,
}
impl LauncherLocale {
    pub fn new(language: &str) -> Self {
        let locale = Locale::new(language);
        Self {
            collator: Collator::new(&locale),
        }
    }
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        self.collator.compare(a, b)
    }
    pub fn contains(&self, text: &str, needle: &str) -> bool {
        source_fold(text).contains(&source_fold(needle))
    }
    /// Model always owns category/query/order; only source collation/matching
    /// is supplied. Fold the exact current query once (same scalar semantics).
    pub fn rows(&self, model: &Model) -> Vec<Row> {
        let needle = source_fold(model.query());
        model.visible_rows_by(
            |a, b| self.compare(a, b),
            |text, _| source_fold(text).contains(&needle),
        )
    }
    /// No new registry or launch gate; choose this explicit ordering when the
    /// verified current catalog generation is first projected.
    pub fn apply_catalog(&self, catalog: &Catalog, launcher: &mut Launcher) -> bool {
        catalog.apply_launcher_by(launcher, |a, b| self.compare(a, b))
    }
}
#[cfg(test)]
#[path = "locale_tests.rs"]
mod tests;
