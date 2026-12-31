// Copyright 2026 Reion Wong <reionwong@gmail.com> (original Cutefish source)
// Copyright 2026 Medusa OS contributors (Lawn launcher adaptations)
// SPDX-License-Identifier: BSD-3-Clause
//! Ordinary view's page/search selection. Geometry and arrows remain the exact reference formulas.
use super::metrics::{Direction, move_selection, pages_for};
use super::model::Row;
/// A stale positional index is never a launch authority. Preserve the selected
/// row ID only while that same row is still on the visible page.
#[derive(Debug, Default)]
pub enum StableSelection {
    #[default]
    Idle,
    Row(String),
    Invalidated,
}
impl StableSelection {
    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
    pub fn capture(&mut self, rows: &[Row], index: Option<usize>) {
        *self = index
            .and_then(|i| rows.get(i))
            .map_or(Self::Idle, |r| Self::Row(r.id.clone()));
    }
    pub fn resolve(&mut self, rows: &[Row], page: usize, capacity: usize) -> Option<usize> {
        let Self::Row(id) = self else { return None };
        let index = rows.iter().position(|r| &r.id == id);
        if let Some(i) = index.filter(|i| i / capacity.max(1) == page) {
            Some(i)
        } else {
            *self = Self::Invalidated;
            None
        }
    }
    pub fn enter(
        &mut self,
        rows: &[Row],
        page: usize,
        capacity: usize,
        search_fallback: bool,
    ) -> Option<usize> {
        self.resolve(rows, page, capacity).or_else(|| {
            (matches!(self, Self::Idle) && search_fallback && page == 0 && !rows.is_empty())
                .then_some(0)
        })
    }
}

#[derive(Debug, Default)]
pub struct Navigation {
    pub page: usize,
    pub selected: Option<usize>,
    pub home: usize,
    before_search: usize,
    searching: bool,
}
impl Navigation {
    pub fn query(&mut self, active: bool, total: usize, origin_all: bool) {
        if active && !self.searching {
            self.before_search = self.page;
            if origin_all {
                self.home = self.page;
            }
        }
        if active {
            self.page = 0;
            self.selected = (total > 0).then_some(0);
        } else if self.searching {
            self.page = self.before_search;
            self.selected = None;
        }
        self.searching = active;
    }
    pub fn category(&mut self, was_all: bool, all: bool) {
        if was_all && !self.searching {
            self.home = self.page;
        }
        self.searching = false;
        self.page = if all { self.home } else { 0 };
        self.selected = None;
    }
    pub fn clamp(&mut self, total: usize, capacity: usize) {
        self.page = self.page.min(pages_for(total, capacity).saturating_sub(1));
        if self
            .selected
            .is_some_and(|i| i >= total || i / capacity.max(1) != self.page)
        {
            self.selected = None;
        }
    }
    pub fn set_page(&mut self, page: usize, total: usize, capacity: usize) {
        self.page = page.min(pages_for(total, capacity).saturating_sub(1));
        self.selected = None;
    }
    pub fn arrow(&mut self, direction: Direction, total: usize, columns: usize, capacity: usize) {
        self.clamp(total, capacity);
        if let Some(index) = move_selection(
            self.selected,
            self.page,
            total,
            columns,
            capacity,
            direction,
        ) {
            self.selected = Some(index);
            self.page = index / capacity.max(1);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_and_clear_restore_page_and_category() {
        let mut n = Navigation::default();
        n.set_page(2, 100, 24);
        n.query(true, 2, true);
        assert_eq!((n.page, n.selected), (0, Some(0)));
        n.query(true, 1, true);
        n.query(false, 100, true);
        n.clamp(100, 24);
        assert_eq!(n.page, 2);
        n.category(true, false);
        assert_eq!((n.page, n.home), (0, 2));
        n.category(false, true);
        assert_eq!(n.page, 2);
    }
    #[test]
    fn choosing_category_during_search_preserves_origin_all_page() {
        let mut n = Navigation::default();
        n.set_page(2, 100, 24);
        n.query(true, 3, true);
        n.category(true, false);
        n.category(false, true);
        assert_eq!(n.page, 2);
    }
    fn rows(ids: &[&str]) -> Vec<Row> {
        ids.iter()
            .map(|id| Row {
                id: (*id).into(),
                name: (*id).into(),
                icon: String::new(),
                children: vec![],
                new_installed: false,
            })
            .collect()
    }
    #[test]
    fn catalog_removal_preserves_identity_or_blocks_enter_never_shifts_target() {
        let mut s = StableSelection::default();
        s.capture(&rows(&["A", "B", "C"]), Some(1));
        assert_eq!(s.enter(&rows(&["B", "C"]), 0, 3, false), Some(0)); // still B, not C
        assert_eq!(s.enter(&rows(&["C"]), 0, 3, true), None); // selected B vanished; no fallback
        assert_eq!(s.enter(&rows(&["C"]), 0, 3, true), None);
        s.capture(&rows(&["C"]), Some(0));
        assert_eq!(s.enter(&rows(&["C"]), 0, 3, false), Some(0));
    }
    #[test]
    fn folder_or_root_resize_invalidates_selection_off_visible_page() {
        let children = rows(&["a", "b", "c", "d", "e", "f"]);
        let mut s = StableSelection::default();
        s.capture(&children, Some(4));
        assert_eq!(s.resolve(&children, 1, 4), Some(4));
        // Current folder/root page clamps to 0; old value would silently open e.
        assert_eq!(s.enter(&children, 0, 3, true), None);
        s.capture(&children, Some(1));
        assert_eq!(s.enter(&[], 0, 3, true), None); // absent folder/catalog
    }
    #[test]
    fn empty_results_do_not_activate_stale_item() {
        let mut n = Navigation::default();
        n.arrow(Direction::Right, 15, 6, 24);
        assert_eq!(n.selected, Some(0));
        n.clamp(0, 24);
        n.arrow(Direction::Right, 0, 6, 24);
        assert_eq!((n.page, n.selected), (0, None));
    }
}
