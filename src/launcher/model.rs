// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//
// Standalone state adapted from Lawn compositor 86927660c7290623300d660774ddb15ef24648cd
// src/shell/launchpad/{launchpad_model.rs,launchpad_category.rs,tests.rs} and
// its original windowed/fullscreen launchpad models. See LICENSES for
// the retained copyright and license notice.
//
// No files, desktop parsing, external launch, or compositor ownership here.
// The host supplies *complete*, already filtered catalog snapshots. The
// layout deliberately keeps invisible IDs and their positions, rather than
// deleting them when a catalog is temporarily absent.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// Shared with the exact source-derived local search draft.
pub(crate) fn normalize_query(query: &str) -> &str {
    query.trim_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c))
}

pub const ALL: &str = "All";
pub const FAVORITES: &str = "Favorites";
pub const OTHER: &str = "Other";

pub const CATEGORY_IDS: [&str; 14] = [
    ALL,
    "AudioVideo",
    "Development",
    "Education",
    "Game",
    "Graphics",
    "Network",
    "Office",
    "Science",
    "HealthFitness",
    "Settings",
    "System",
    "Utility",
    OTHER,
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub comment: String,
    pub icon: String,
    pub categories: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub children: Vec<String>,
}

/// Persistable shared order and Favorites. A missing application is dormant:
/// its ID remains in order/folders/favorites/known and can become visible again.
/// `initialized` distinguishes an empty first scan from a previously saved empty
/// catalog. Only a completed catalog snapshot may initialize this layout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub initialized: bool,
    pub order: Vec<String>,
    pub folders: Vec<Folder>,
    pub favorites: Vec<String>,
    pub known: Vec<String>,
    pub new_installed: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub children: Vec<Row>,
    pub new_installed: bool,
}

impl Row {
    pub fn is_folder(&self) -> bool {
        is_folder_id(&self.id)
    }
}

fn is_folder_id(id: &str) -> bool {
    id.starts_with("folder:")
}

// Keep model mutations within the persistent label/identity byte boundary.
const MAX_LABEL_BYTES: usize = 4096;

fn valid_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LABEL_BYTES
        && !is_folder_id(id)
        && !id.chars().any(char::is_control)
}

fn valid_folder_name(name: &str) -> bool {
    // The original folder model permits an empty title.
    name.len() <= MAX_LABEL_BYTES && !name.chars().any(char::is_control)
}

fn folder_number(id: &str) -> Option<u64> {
    let suffix = id.strip_prefix("folder:")?;
    let number = suffix.parse::<u64>().ok()?;
    (number > 0 && suffix == number.to_string()).then_some(number)
}

/// Fixed categories, including Audio/Video aliases and Other fallback.
/// Vendor labels are not promoted to new categories.
pub fn launchpad_categories(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = CATEGORY_IDS
        .iter()
        .filter(|&&category| {
            !matches!(category, ALL | OTHER)
                && tags.iter().any(|tag| {
                    tag == category
                        || (category == "AudioVideo" && matches!(tag.as_str(), "Audio" | "Video"))
                })
        })
        .map(|&category| category.to_owned())
        .collect();
    if out.is_empty() {
        out.push(OTHER.into());
    }
    out
}

fn stable_dedup(values: &mut Vec<String>, valid: impl Fn(&str) -> bool) {
    let mut seen = BTreeSet::new();
    values.retain(|id| valid(id) && seen.insert(id.clone()));
}

impl Layout {
    /// Protect the view against duplicate/root-folder/nested targets even if
    /// a hand-edited config reached the model. Valid dormant entries survive.
    pub fn normalize(&mut self) {
        let mut folders = BTreeMap::new();
        for folder in std::mem::take(&mut self.folders) {
            if folder_number(&folder.id).is_some() {
                folders.entry(folder.id.clone()).or_insert(folder);
            }
        }
        let mut seen = BTreeSet::new();
        let mut normalized_order = Vec::new();
        let mut normalized_folders = Vec::new();
        for id in std::mem::take(&mut self.order) {
            if seen.contains(&id) {
                continue;
            }
            if is_folder_id(&id) {
                let Some(mut folder) = folders.remove(&id) else {
                    continue;
                };
                folder
                    .children
                    .retain(|child| valid_app_id(child) && seen.insert(child.clone()));
                if folder.children.is_empty() {
                    continue;
                }
                seen.insert(id.clone());
                normalized_folders.push(folder);
            } else if !valid_app_id(&id) || !seen.insert(id.clone()) {
                continue;
            }
            normalized_order.push(id);
        }
        self.order = normalized_order;
        self.folders = normalized_folders;
        stable_dedup(&mut self.favorites, valid_app_id);
        stable_dedup(&mut self.known, valid_app_id);
        stable_dedup(&mut self.new_installed, valid_app_id);
        // Known includes layout members, including dormant members restored
        // from saved state. This also accommodates older complete layouts.
        for id in self.ordered_application_ids() {
            if !self.known.contains(&id) {
                self.known.push(id);
            }
        }
        let known: BTreeSet<_> = self.known.iter().collect();
        self.new_installed.retain(|id| known.contains(id));
    }

    fn ordered_application_ids(&self) -> Vec<String> {
        self.order
            .iter()
            .flat_map(|id| {
                if is_folder_id(id) {
                    self.folders
                        .iter()
                        .find(|folder| folder.id == *id)
                        .map(|folder| folder.children.clone())
                        .unwrap_or_default()
                } else {
                    vec![id.clone()]
                }
            })
            .collect()
    }
}

/// Fallback ordering when no explicit verified session collation was supplied.
/// Host can use the exact Toolkit collator via reconcile_by()/visible_rows_by().
fn default_compare(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// Exact upstream catalog.rs uses ICU simple *scalar* folding, not full
/// casefold or lowercase expansion. Pure compiled ICU data; no locale or
/// environment lookup is needed for matching.
pub(crate) fn source_fold(text: &str) -> String {
    let mapper = icu_casemap::CaseMapper::new();
    text.chars().map(|c| mapper.simple_fold(c)).collect()
}
fn default_contains(text: &str, needle: &str) -> bool {
    source_fold(text).contains(&source_fold(needle))
}

#[derive(Clone, Debug)]
pub struct Model {
    layout: Layout,
    apps: BTreeMap<String, App>,
    category: String,
    query: String,
    opened_unknown: BTreeSet<String>,
    reorder_base: Option<(Vec<String>, Vec<Folder>)>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new(Layout::default())
    }
}

impl Model {
    pub fn new(mut layout: Layout) -> Self {
        layout.normalize();
        Self {
            layout,
            apps: BTreeMap::new(),
            category: ALL.into(),
            query: String::new(),
            opened_unknown: BTreeSet::new(),
            reorder_base: None,
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn reconcile(&mut self, apps: Vec<App>) {
        self.reconcile_by(apps, default_compare);
    }

    /// Reconcile a complete snapshot in its registry order. First scan is
    /// locale-sorted and has no badges; later fresh identities append, while
    /// disappeared IDs stay dormant in their previous positions.
    pub fn reconcile_by(&mut self, apps: Vec<App>, compare: impl Fn(&str, &str) -> Ordering) {
        let first = !self.layout.initialized;
        let mut in_order = Vec::new();
        let mut map = BTreeMap::new();
        for mut app in apps {
            if !valid_app_id(&app.id) || map.contains_key(&app.id) {
                continue;
            }
            app.categories = launchpad_categories(&app.categories);
            in_order.push(app.id.clone());
            map.insert(app.id.clone(), app);
        }
        if first {
            in_order.sort_by(|a, b| compare(&map[a].name, &map[b].name).then_with(|| a.cmp(b)));
        }
        let mut placed: BTreeSet<_> = self.layout.ordered_application_ids().into_iter().collect();
        let mut known: BTreeSet<_> = self.layout.known.iter().cloned().collect();
        for id in in_order {
            if placed.insert(id.clone()) {
                self.layout.order.push(id.clone());
            }
            if known.insert(id.clone()) {
                self.layout.known.push(id.clone());
                if !first && !self.opened_unknown.remove(&id) {
                    self.layout.new_installed.push(id);
                }
            } else {
                self.opened_unknown.remove(&id);
            }
        }
        self.layout.initialized = true;
        self.apps = map;
        if self.category != FAVORITES && !self.categories().contains(&self.category) {
            self.category = ALL.into();
        }
    }

    /// Owner loss is not a successful empty scan. Retire only the displayed
    /// metadata; persisted order, folders, favorites, known IDs and initial
    /// catalog status stay exactly as they were.
    pub(crate) fn clear_catalog_display(&mut self) {
        self.apps.clear();
    }

    pub fn app(&self, id: &str) -> Option<&App> {
        self.apps.get(id)
    }

    fn app_row(&self, id: &str) -> Option<Row> {
        let app = self.app(id)?;
        Some(Row {
            id: id.to_owned(),
            name: app.name.clone(),
            icon: app.icon.clone(),
            children: Vec::new(),
            new_installed: self.layout.new_installed.iter().any(|badge| badge == id),
        })
    }

    pub fn row(&self, id: &str) -> Option<Row> {
        if !is_folder_id(id) {
            return self.app_row(id);
        }
        let folder = self.layout.folders.iter().find(|folder| folder.id == id)?;
        let children: Vec<_> = folder
            .children
            .iter()
            .filter_map(|id| self.app_row(id))
            .collect();
        if children.is_empty() {
            return None;
        }
        Some(Row {
            id: folder.id.clone(),
            name: folder.name.clone(),
            icon: String::new(),
            new_installed: children.iter().any(|child| child.new_installed),
            children,
        })
    }

    pub fn ordered_rows(&self) -> Vec<Row> {
        self.layout
            .order
            .iter()
            .filter_map(|id| self.row(id))
            .collect()
    }

    pub fn categories(&self) -> Vec<String> {
        std::iter::once(FAVORITES)
            .chain(CATEGORY_IDS.into_iter().filter(|&category| {
                category == ALL
                    || self
                        .apps
                        .values()
                        .any(|app| app.categories.iter().any(|tag| tag == category))
            }))
            .map(str::to_owned)
            .collect()
    }

    pub fn category(&self) -> &str {
        &self.category
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn filtered(&self) -> bool {
        !self.query.is_empty() || self.category != ALL
    }

    /// User selecting a sidebar item ends the global search (view semantics).
    pub fn select_category(&mut self, category: &str) {
        self.category = if self.categories().iter().any(|c| c == category) {
            category.into()
        } else {
            ALL.into()
        };
        self.query.clear();
    }

    /// Search is global across all roots and folder members, independent of
    /// active category. Clearing it restores the still-selected category.
    pub fn set_query(&mut self, query: &str) {
        self.query = normalize_query(query).into();
    }

    pub fn visible_rows(&self) -> Vec<Row> {
        self.visible_rows_by(default_compare, default_contains)
    }

    /// Category rows are flattened and localized name-sorted with ID tie
    /// break. Search rows are flattened in personal order, not resorted.
    pub fn visible_rows_by(
        &self,
        compare: impl Fn(&str, &str) -> Ordering,
        contains: impl Fn(&str, &str) -> bool,
    ) -> Vec<Row> {
        if !self.filtered() {
            return self.ordered_rows();
        }
        if self.query.is_empty() && self.category == FAVORITES {
            return self
                .layout
                .favorites
                .iter()
                .filter_map(|id| self.app_row(id))
                .collect();
        }
        let mut rows: Vec<_> = self
            .layout
            .ordered_application_ids()
            .iter()
            .filter_map(|id| self.app(id))
            .filter(|app| {
                if self.query.is_empty() {
                    app.categories
                        .iter()
                        .any(|category| category == &self.category)
                } else {
                    [&app.name, &app.generic_name, &app.comment, &app.id]
                        .into_iter()
                        .any(|field| contains(field, &self.query))
                }
            })
            .filter_map(|app| self.app_row(&app.id))
            .collect();
        if self.query.is_empty() {
            rows.sort_by(|a, b| compare(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
        }
        rows
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.layout.favorites.iter().any(|favorite| favorite == id)
    }

    pub fn set_favorite(&mut self, id: &str, value: bool) -> bool {
        if !valid_app_id(id) || self.is_favorite(id) == value {
            return false;
        }
        if value {
            if self.app(id).is_none() {
                return false;
            }
            self.layout.favorites.push(id.into());
        } else {
            self.layout.favorites.retain(|favorite| favorite != id);
        }
        true
    }

    /// Clear only a real observed launch, or consume a launch notification
    /// racing the first appearance of the application. A mere click is not
    /// evidence: callers must invoke this once the launch succeeds.
    pub fn mark_opened(&mut self, id: &str) -> bool {
        if !valid_app_id(id) {
            return false;
        }
        let before = self.layout.new_installed.len();
        self.layout.new_installed.retain(|badge| badge != id);
        if !self.layout.known.iter().any(|known| known == id) {
            self.opened_unknown.insert(id.into());
        }
        before != self.layout.new_installed.len()
    }

    pub fn folder_of(&self, id: &str) -> Option<&str> {
        self.layout
            .folders
            .iter()
            .find(|folder| folder.children.iter().any(|child| child == id))
            .map(|folder| folder.id.as_str())
    }

    fn top_index(&self, id: &str) -> Option<usize> {
        self.layout.order.iter().position(|member| member == id)
    }

    fn folder_index(&self, id: &str) -> Option<usize> {
        self.layout
            .folders
            .iter()
            .position(|folder| folder.id == id)
    }

    fn new_folder_id(&self) -> String {
        let used: BTreeSet<_> = self
            .layout
            .folders
            .iter()
            .chain(self.reorder_base.iter().flat_map(|(_, folders)| folders))
            .filter_map(|folder| folder_number(&folder.id))
            .collect();
        if let Some(next) = used.iter().next_back().copied().unwrap_or(0).checked_add(1) {
            return format!("folder:{next}");
        }
        // A corrupt/manual config containing MAX should not overflow.
        (1..=u64::MAX)
            .find(|id| !used.contains(id))
            .map(|id| format!("folder:{id}"))
            .expect("finite folder collection")
    }

    pub fn new_folder_name(&self, base: &str) -> String {
        let used: BTreeSet<_> = self
            .layout
            .folders
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        if !used.contains(base) {
            return base.into();
        }
        for number in 2..=u64::MAX {
            let name = format!("{base} {number}");
            if !used.contains(name.as_str()) {
                return name;
            }
        }
        unreachable!("finite folder collection")
    }

    pub fn create_folder(&mut self, id: &str, name: &str) -> Option<String> {
        if self.filtered() || self.app(id).is_none() || !valid_folder_name(name) {
            return None;
        }
        let index = self.top_index(id)?;
        let folder = self.new_folder_id();
        self.layout.order[index] = folder.clone();
        self.layout.folders.push(Folder {
            id: folder.clone(),
            name: name.into(),
            children: vec![id.into()],
        });
        Some(folder)
    }

    pub fn rename_folder(&mut self, folder: &str, name: &str) -> bool {
        if self.filtered() || self.row(folder).is_none() || !valid_folder_name(name) {
            return false;
        }
        let Some(index) = self.folder_index(folder) else {
            return false;
        };
        if self.layout.folders[index].name == name {
            return false;
        }
        self.layout.folders[index].name = name.into();
        true
    }

    pub fn ungroup(&mut self, folder: &str) -> bool {
        if self.filtered() || self.row(folder).is_none() {
            return false;
        }
        let (Some(top), Some(index)) = (self.top_index(folder), self.folder_index(folder)) else {
            return false;
        };
        let folder = self.layout.folders.remove(index);
        // Include dormant children so explicitly ungrouping cannot strand or
        // resurrect them in the now-deleted folder.
        self.layout.order.splice(top..=top, folder.children);
        true
    }

    /// Remove an active app from its current position. Explicit extraction
    /// collapses an empty/singleton folder only when the last member is
    /// currently visible. A remaining dormant member retains its folder.
    fn detach_app(&mut self, id: &str) -> bool {
        if self.app(id).is_none() {
            return false;
        }
        if let Some(index) = self.top_index(id) {
            self.layout.order.remove(index);
            return true;
        }
        let Some(folder) = self.folder_of(id).map(str::to_owned) else {
            return false;
        };
        let (Some(top), Some(index)) = (self.top_index(&folder), self.folder_index(&folder)) else {
            return false;
        };
        self.layout.folders[index]
            .children
            .retain(|child| child != id);
        let children = &self.layout.folders[index].children;
        if children.is_empty() {
            self.layout.folders.remove(index);
            self.layout.order.remove(top);
        } else if children.len() == 1 && self.apps.contains_key(&children[0]) {
            let row = self.layout.folders.remove(index);
            self.layout.order[top] = row.children.into_iter().next().unwrap();
        }
        true
    }

    pub fn remove_from_folder(&mut self, id: &str) -> bool {
        if self.filtered() {
            return false;
        }
        let Some(folder) = self.folder_of(id).map(str::to_owned) else {
            return false;
        };
        let Some(index) = self.top_index(&folder) else {
            return false;
        };
        let count = self.layout.order.len();
        if !self.detach_app(id) {
            return false;
        }
        let stays = self.layout.order.len() == count;
        self.layout
            .order
            .insert(index + usize::from(stays), id.into());
        true
    }

    pub fn move_to_folder(&mut self, id: &str, folder: &str) -> bool {
        if !is_folder_id(folder) {
            return false;
        }
        self.merge_named(id, folder, "").is_some()
    }

    pub fn merge(&mut self, moved: &str, target: &str) -> Option<String> {
        let name = self.new_folder_name("New Folder");
        self.merge_named(moved, target, &name)
    }

    pub fn merge_named(&mut self, moved: &str, target: &str, name: &str) -> Option<String> {
        if self.filtered()
            || moved == target
            || self.app(moved).is_none()
            || self.row(target).is_none()
            || self.folder_of(moved) == Some(target)
            || (!is_folder_id(target) && !valid_folder_name(name))
        {
            return None;
        }
        self.top_index(target)?;
        // Preselect a folder ID while all currently visible/dormant IDs still
        // exist. This avoids accidentally reusing a collapsed source ID.
        let destination = if is_folder_id(target) {
            target.into()
        } else {
            self.new_folder_id()
        };
        if !self.detach_app(moved) {
            return None;
        }
        let index = self
            .top_index(target)
            .expect("distinct root target retained");
        if !is_folder_id(target) {
            self.layout.order[index] = destination.clone();
            self.layout.folders.push(Folder {
                id: destination.clone(),
                name: name.into(),
                children: vec![target.into()],
            });
        }
        let index = self
            .folder_index(&destination)
            .expect("target folder exists");
        self.layout.folders[index].children.push(moved.into());
        Some(destination)
    }

    /// Move within the same list (root or same folder). Dormant runs stay
    /// anchored after their preceding visible neighbor, including a move of
    /// that neighbor. Moving across folder boundaries uses merge/extract.
    pub fn reorder(&mut self, id: &str, before: Option<&str>) -> bool {
        if self.filtered() || self.row(id).is_none() || before == Some(id) {
            return false;
        }
        if let Some(folder) = self.folder_of(id).map(str::to_owned) {
            let Some(index) = self.folder_index(&folder) else {
                return false;
            };
            let active: BTreeSet<_> = self.apps.keys().cloned().collect();
            if before.is_some_and(|target| {
                self.folder_of(target) != Some(folder.as_str()) || !active.contains(target)
            }) {
                return false;
            }
            return move_visible_block(
                &mut self.layout.folders[index].children,
                id,
                before,
                &active,
            );
        }
        let active: BTreeSet<_> = self.ordered_rows().into_iter().map(|row| row.id).collect();
        move_visible_block(&mut self.layout.order, id, before, &active)
    }

    pub fn begin_reorder(&mut self) -> bool {
        if self.filtered() || self.reorder_base.is_some() {
            return false;
        }
        self.reorder_base = Some((self.layout.order.clone(), self.layout.folders.clone()));
        true
    }

    pub fn has_active_reorder(&self) -> bool {
        self.reorder_base.is_some()
    }

    /// Roll back only structure. Catalog changes, actual launches/new badges
    /// and Favorites during the gesture survive. Callers defer persisting
    /// structural changes until this completes.
    pub fn end_reorder(&mut self, keep: bool) -> bool {
        let Some((order, folders)) = self.reorder_base.take() else {
            return false;
        };
        if !keep {
            let current_ids = self.layout.ordered_application_ids();
            self.layout.order = order;
            self.layout.folders = folders;
            let mut placed: BTreeSet<_> =
                self.layout.ordered_application_ids().into_iter().collect();
            for id in current_ids {
                if placed.insert(id.clone()) {
                    self.layout.order.push(id);
                }
            }
        }
        true
    }
}

fn move_visible_block(
    items: &mut Vec<String>,
    id: &str,
    before: Option<&str>,
    active: &BTreeSet<String>,
) -> bool {
    if !active.contains(id)
        || before == Some(id)
        || before.is_some_and(|target| !active.contains(target))
    {
        return false;
    }
    let Some(start) = items.iter().position(|item| item == id) else {
        return false;
    };
    let end = items[start + 1..]
        .iter()
        .position(|item| active.contains(item))
        .map_or(items.len(), |offset| start + 1 + offset);
    let destination = if let Some(target) = before {
        let Some(index) = items.iter().position(|item| item == target) else {
            return false;
        };
        index
    } else {
        items.len()
    };
    if destination >= start && destination <= end {
        return false;
    }
    let width = end - start;
    let block: Vec<_> = items.drain(start..end).collect();
    let index = if destination > end {
        destination - width
    } else {
        destination
    };
    items.splice(index..index, block);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, categories: &[&str]) -> App {
        App {
            id: id.into(),
            name: name.into(),
            icon: format!("{id}-icon"),
            categories: categories.iter().map(|x| (*x).into()).collect(),
            ..Default::default()
        }
    }
    fn fixture() -> Vec<App> {
        let mut alpha = app("alpha", "Alpha", &["Game"]);
        alpha.generic_name = "Browser".into();
        let mut mid = app("mid", "École", &["Office", "Utility"]);
        mid.comment = "Образование".into();
        vec![app("zeta", "Zeta", &["Video"]), mid, alpha]
    }
    fn ids(rows: Vec<Row>) -> Vec<String> {
        rows.into_iter().map(|row| row.id).collect()
    }
    fn root(model: &Model) -> Vec<String> {
        ids(model.ordered_rows())
    }
    fn children(model: &Model, folder: &str) -> Vec<String> {
        ids(model.row(folder).unwrap().children)
    }

    #[test]
    fn first_scan_sorts_then_preserves_personal_order_and_new_badges() {
        let mut model = Model::default();
        // An explicit comparator stands in for the renderer's locale collator.
        let compare = |a: &str, b: &str| a.replace('É', "E").cmp(&b.replace('É', "E"));
        model.reconcile_by(fixture(), compare);
        assert_eq!(root(&model), ["alpha", "mid", "zeta"]);
        assert!(model.ordered_rows().iter().all(|row| !row.new_installed));
        assert!(model.reorder("zeta", Some("alpha")));
        let mut catalog = fixture();
        catalog.push(app("beta", "Beta", &[]));
        model.reconcile(catalog.clone());
        assert_eq!(root(&model), ["zeta", "alpha", "mid", "beta"]);
        assert!(model.row("beta").unwrap().new_installed);
        let mut restored = Model::new(model.layout().clone());
        restored.reconcile(catalog);
        assert_eq!(root(&restored), ["zeta", "alpha", "mid", "beta"]);
        assert!(restored.row("beta").unwrap().new_installed);
        assert!(restored.mark_opened("beta"));
        assert!(!restored.row("beta").unwrap().new_installed);
    }

    #[test]
    fn classic_favorites_independent_from_order_and_dormant_members() {
        let layout = Layout {
            initialized: true,
            order: vec!["folder:1".into(), "mid".into()],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "Collection".into(),
                children: vec!["alpha".into(), "zeta".into()],
            }],
            ..Default::default()
        };
        let mut model = Model::new(layout);
        model.reconcile(fixture());
        assert_eq!(model.category(), ALL);
        assert_eq!(root(&model), ["folder:1", "mid"]);
        for id in ["mid", "zeta", "alpha"] {
            assert!(model.set_favorite(id, true));
        }
        assert!(!model.set_favorite("zeta", true));
        assert!(!model.set_favorite("folder:1", true));
        model.select_category(FAVORITES);
        assert_eq!(ids(model.visible_rows()), ["mid", "zeta", "alpha"]);
        assert!(model.set_favorite("zeta", false));
        assert!(model.set_favorite("zeta", true));
        assert_eq!(ids(model.visible_rows()), ["mid", "alpha", "zeta"]);
        model.reconcile(vec![fixture().remove(0)]);
        assert_eq!(ids(model.visible_rows()), ["zeta"]);
        assert!(model.is_favorite("alpha"));
        assert!(model.is_favorite("mid"));
        model.set_query("Образование");
        assert!(model.visible_rows().is_empty());
        model.set_query("");
        model.reconcile(fixture());
        assert_eq!(ids(model.visible_rows()), ["mid", "alpha", "zeta"]);
        assert!(!model.row("mid").unwrap().new_installed);
    }

    #[test]
    fn global_unicode_search_is_personal_order_and_clear_restores_category() {
        let mut model = Model::new(Layout {
            initialized: true,
            order: vec!["zeta".into(), "folder:1".into()],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "Folder".into(),
                children: vec!["mid".into(), "alpha".into()],
            }],
            ..Default::default()
        });
        let mut catalog = fixture();
        catalog[0].comment = "ОБРАЗОВАНИЕ".into();
        model.reconcile(catalog);
        model.select_category("Game");
        assert_eq!(ids(model.visible_rows()), ["alpha"]);
        model.set_query(" образование ");
        assert_eq!(ids(model.visible_rows()), ["zeta", "mid"]);
        assert_eq!(model.category(), "Game");
        model.set_query("éC");
        assert_eq!(ids(model.visible_rows()), ["mid"]);
        model.set_query(" browser ");
        assert_eq!(ids(model.visible_rows()), ["alpha"]);
        model.set_query("");
        assert_eq!(ids(model.visible_rows()), ["alpha"]);
        model.set_query("zeta");
        assert_eq!(ids(model.visible_rows()), ["zeta"]);
        model.select_category("Office");
        assert_eq!(model.query(), "");
        assert_eq!(ids(model.visible_rows()), ["mid"]);
        // Search ignores folder labels.
        model.set_query("Folder");
        assert!(model.visible_rows().is_empty());
    }

    #[test]
    fn category_aliases_multiple_members_and_native_comparator_hook() {
        assert_eq!(
            launchpad_categories(&[
                "Audio".into(),
                "Video".into(),
                "Utility".into(),
                "Vendor".into()
            ]),
            ["AudioVideo", "Utility"]
        );
        assert_eq!(
            launchpad_categories(&["All".into(), "Other".into()]),
            [OTHER]
        );
        let mut model = Model::default();
        model.reconcile(vec![
            app("b", "Zeta", &["Network", "Audio"]),
            app("a", "Alpha", &["Network"]),
            app("x", "X", &["Unknown"]),
        ]);
        assert_eq!(
            model.categories(),
            [FAVORITES, ALL, "AudioVideo", "Network", OTHER]
        );
        model.select_category("Network");
        assert_eq!(ids(model.visible_rows()), ["a", "b"]);
        assert_eq!(
            ids(model.visible_rows_by(|a, b| b.cmp(a), default_contains)),
            ["b", "a"]
        );
        model.select_category("Missing");
        assert_eq!(model.category(), ALL);
    }

    #[test]
    fn folder_merge_target_first_rename_reorder_extract_and_ungroup() {
        let mut model = Model::default();
        model.reconcile_by(fixture(), |a, b| {
            a.replace('É', "E").cmp(&b.replace('É', "E"))
        });
        let folder = model.merge_named("zeta", "alpha", "Work").unwrap();
        assert_eq!(folder, "folder:1");
        assert_eq!(children(&model, &folder), ["alpha", "zeta"]);
        assert!(!model.move_to_folder("zeta", &folder));
        assert!(model.merge(&folder, "mid").is_none());
        model.set_query("zeta");
        assert_eq!(ids(model.visible_rows()), ["zeta"]);
        assert!(!model.remove_from_folder("zeta"));
        assert!(!model.ungroup(&folder));
        assert!(!model.reorder("zeta", Some("alpha")));
        model.set_query("");
        assert!(model.rename_folder(&folder, "Games"));
        assert!(model.reorder("zeta", Some("alpha")));
        assert_eq!(children(&model, &folder), ["zeta", "alpha"]);
        let mut restored = Model::new(model.layout().clone());
        restored.reconcile(fixture());
        assert_eq!(children(&restored, &folder), ["zeta", "alpha"]);
        assert!(restored.remove_from_folder("alpha"));
        assert_eq!(root(&restored), ["zeta", "alpha", "mid"]);
        assert!(restored.row(&folder).is_none());
        let one = restored.create_folder("alpha", "One").unwrap();
        assert_eq!(one, "folder:1");
        assert!(restored.move_to_folder("mid", &one));
        assert!(restored.ungroup(&one));
        assert_eq!(root(&restored), ["zeta", "alpha", "mid"]);
    }

    #[test]
    fn missing_folder_children_and_neighbors_restore_across_reload() {
        let layout = Layout {
            initialized: true,
            order: vec![
                "zeta".into(),
                "folder:1".into(),
                "mid".into(),
                "folder:2".into(),
            ],
            folders: vec![
                Folder {
                    id: "folder:1".into(),
                    name: "Games".into(),
                    children: vec!["alpha".into(), "beta".into()],
                },
                Folder {
                    id: "folder:2".into(),
                    name: "Tools".into(),
                    children: vec!["gamma".into()],
                },
            ],
            ..Default::default()
        };
        let mut all = fixture();
        all.push(app("beta", "Beta", &[]));
        all.push(app("gamma", "Gamma", &[]));
        let mut model = Model::new(layout);
        model.reconcile(all.clone());
        model.reconcile(vec![app("beta", "Beta", &[]), app("mid", "Middle", &[])]);
        assert_eq!(root(&model), ["folder:1", "mid"]);
        assert_eq!(children(&model, "folder:1"), ["beta"]);
        assert_eq!(
            model.layout().order,
            ["zeta", "folder:1", "mid", "folder:2"]
        );
        assert_eq!(model.layout().folders[0].children, ["alpha", "beta"]);
        let mut restored = Model::new(model.layout().clone());
        restored.reconcile(vec![app("beta", "Beta", &[]), app("mid", "Middle", &[])]);
        let new = restored.create_folder("mid", "New").unwrap();
        assert_eq!(new, "folder:3");
        assert!(restored.ungroup(&new));
        restored.reconcile(all);
        assert_eq!(root(&restored), ["zeta", "folder:1", "mid", "folder:2"]);
        assert_eq!(children(&restored, "folder:1"), ["alpha", "beta"]);
        assert_eq!(children(&restored, "folder:2"), ["gamma"]);
        assert!(!restored.row("gamma").unwrap().new_installed);
    }

    #[test]
    fn two_absent_neighbors_follow_moved_anchor_then_return_in_order() {
        let mut model = Model::new(Layout {
            initialized: true,
            order: ["alpha", "beta", "mid", "zeta"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            ..Default::default()
        });
        let mut all = fixture();
        all.push(app("beta", "Beta", &[]));
        model.reconcile(all.clone());
        model.reconcile(vec![app("alpha", "Alpha", &[]), app("zeta", "Zeta", &[])]);
        assert!(model.reorder("alpha", None));
        model.reconcile(vec![
            app("alpha", "Alpha", &[]),
            app("mid", "Mid", &[]),
            app("zeta", "Zeta", &[]),
        ]);
        assert_eq!(root(&model), ["zeta", "alpha", "mid"]);
        model.reconcile(all);
        assert_eq!(root(&model), ["zeta", "alpha", "beta", "mid"]);
    }

    #[test]
    fn cancelled_drag_preserves_concurrent_catalog_and_badges_and_favorites() {
        let mut model = Model::default();
        let mut catalog = vec![app("alpha", "Alpha", &[]), app("mid", "Mid", &[])];
        model.reconcile(catalog.clone());
        assert!(model.begin_reorder());
        assert!(!model.begin_reorder());
        assert!(model.reorder("mid", Some("alpha")));
        catalog.push(app("beta", "Beta", &[]));
        catalog.push(app("zeta", "Zeta", &[]));
        model.reconcile(catalog);
        assert!(model.mark_opened("beta"));
        assert!(model.set_favorite("zeta", true));
        let folder = model.merge_named("beta", "mid", "Temporary").unwrap();
        assert!(model.row(&folder).is_some());
        assert!(model.end_reorder(false));
        assert_eq!(root(&model), ["alpha", "mid", "beta", "zeta"]);
        assert!(!model.row("beta").unwrap().new_installed);
        assert!(model.row("zeta").unwrap().new_installed);
        assert!(model.is_favorite("zeta"));
        assert!(model.row(&folder).is_none());
        assert!(!model.has_active_reorder());
    }

    #[test]
    fn dormant_only_folder_preserved_after_extract_and_explicit_ungroup() {
        let mut model = Model::new(Layout {
            initialized: true,
            order: vec!["folder:1".into(), "mid".into()],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "Work".into(),
                children: vec!["alpha".into(), "zeta".into()],
            }],
            ..Default::default()
        });
        model.reconcile(vec![app("alpha", "Alpha", &[]), app("mid", "Mid", &[])]);
        assert!(model.remove_from_folder("alpha"));
        assert_eq!(root(&model), ["alpha", "mid"]);
        assert_eq!(model.layout().order, ["folder:1", "alpha", "mid"]);
        model.reconcile(fixture());
        assert_eq!(root(&model), ["folder:1", "alpha", "mid"]);
        assert_eq!(children(&model, "folder:1"), ["zeta"]);
        assert!(model.ungroup("folder:1"));
        assert_eq!(root(&model), ["zeta", "alpha", "mid"]);
    }

    #[test]
    fn known_complete_empty_scan_and_early_launch_notification() {
        let mut model = Model::default();
        model.reconcile(Vec::new());
        assert!(model.layout().initialized);
        assert!(!model.mark_opened("alpha"));
        model.reconcile(vec![app("alpha", "Alpha", &[]), app("beta", "Beta", &[])]);
        assert!(!model.row("alpha").unwrap().new_installed);
        assert!(model.row("beta").unwrap().new_installed);
        model.reconcile(Vec::new());
        assert!(model.mark_opened("beta"));
        model.reconcile(vec![app("beta", "Beta", &[])]);
        assert!(!model.row("beta").unwrap().new_installed);
    }

    #[test]
    fn invalid_layout_cannot_duplicate_or_nest_rows() {
        let mut model = Model::new(Layout {
            initialized: true,
            order: vec![
                "folder:1".into(),
                "alpha".into(),
                "folder:1".into(),
                "folder:2".into(),
                "".into(),
            ],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "Work".into(),
                children: vec!["alpha".into(), "alpha".into(), "folder:2".into(), "".into()],
            }],
            favorites: vec!["alpha".into(), "alpha".into(), "folder:1".into()],
            ..Default::default()
        });
        model.reconcile(vec![
            app("alpha", "Alpha", &[]),
            app("alpha", "Duplicate", &[]),
            app("folder:1", "Invalid", &[]),
            app("zeta", "Zeta", &[]),
        ]);
        assert_eq!(root(&model), ["folder:1", "zeta"]);
        assert_eq!(children(&model, "folder:1"), ["alpha"]);
        assert_eq!(model.layout().favorites, ["alpha"]);
        assert_eq!(model.app("alpha").unwrap().name, "Alpha");
        assert!(!model.reorder("zeta", Some("alpha")));
    }

    #[test]
    fn invalid_names_cannot_mutate_persistable_structure() {
        let mut model = Model::default();
        model.reconcile(vec![app("alpha", "Alpha", &[]), app("zeta", "Zeta", &[])]);
        let base = model.layout().clone();
        assert!(model.create_folder("alpha", "Invalid\nname").is_none());
        assert!(
            model
                .merge_named("zeta", "alpha", &"x".repeat(MAX_LABEL_BYTES + 1))
                .is_none()
        );
        assert_eq!(model.layout(), &base);
        let folder = model.create_folder("alpha", "").unwrap();
        assert!(!model.rename_folder(&folder, "Invalid\rname"));
        assert_eq!(model.row(&folder).unwrap().name, "");
        assert!(model.move_to_folder("zeta", &folder));
    }

    #[test]
    fn full_screen_root_and_search_do_not_require_classic_filter_state() {
        let mut model = Model::new(Layout {
            initialized: true,
            order: vec!["zeta".into(), "folder:1".into(), "mid".into()],
            folders: vec![Folder {
                id: "folder:1".into(),
                name: "Folder".into(),
                children: vec!["alpha".into()],
            }],
            favorites: vec!["mid".into()],
            ..Default::default()
        });
        model.reconcile(fixture());
        assert_eq!(root(&model), ["zeta", "folder:1", "mid"]);
        model.select_category(FAVORITES);
        assert_eq!(ids(model.visible_rows()), ["mid"]);
        assert_eq!(root(&model), ["zeta", "folder:1", "mid"]);
        model.select_category(ALL);
        model.set_query("browser");
        assert_eq!(ids(model.visible_rows()), ["alpha"]);
        model.set_query("");
        assert_eq!(ids(model.visible_rows()), ["zeta", "folder:1", "mid"]);
    }
}
