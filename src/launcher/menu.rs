// SPDX-License-Identifier: GPL-3.0-only
//! Current launcher menu projection. Original behavior: lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b src/ui.rs::menu_rows/menu_action.
//! No desktop link creation, Dock mutation, launch, filesystem or process here.
use super::{
    launch::{EntryKind, VerifiedEntry, ViewPin},
    model::{Model, Row},
};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Scope {
    Root,
    Folder(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Categories,
    Item { scope: Scope, id: String },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Category(String),
    Open { scope: Scope, id: String },
    Rename(String),
    Ungroup(String),
    RemoveFromFolder { folder: String, id: String },
    CreateFolder(String),
    MoveTo { id: String, folder: String },
    Desktop { id: String, entry_revision: u64 },
    Favorite { id: String, value: bool },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub label: String,
    pub action: Action,
}
/// Trusted local presentation snapshot supplied by the host only after
/// actual frame/input admission. These stamps are not native receipts.
/// A new model/catalog/action projection must receive a new frame pin.
pub struct Frame<'a> {
    pub pin: ViewPin,
    pub scope: &'a Scope,
    pub visible: &'a [String],
    pub has_categories: bool,
    pub categories_control_visible: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Menu {
    pin: ViewPin,
    target: Target,
    items: Vec<Item>,
}
impl Menu {
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    /// Consume one exact menu once. Recompute all currently available actions
    /// including labels/entry revisions; never reinterpret an old index,
    /// favorite toggle, folder destination or moved row into a new action.
    pub fn select(
        self,
        current: &Frame<'_>,
        model: &Model,
        entry: Option<&VerifiedEntry>,
        action: &Action,
    ) -> Option<Action> {
        if self.pin != current.pin {
            return None;
        }
        let now = project(current, model, entry, self.target.clone())?;
        if now.items != self.items || !self.items.iter().any(|i| &i.action == action) {
            return None;
        }
        Some(action.clone())
    }
}
/// Local menu incarnation; not a native input token. A reopened menu on
/// the same underlying frame has a different ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuTicket {
    owner: u64,
    serial: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuPresentation {
    ticket: MenuTicket,
    pin: ViewPin,
    target: Target,
    items: Vec<Item>,
}
impl MenuPresentation {
    pub fn ticket(&self) -> MenuTicket {
        self.ticket
    }
    pub fn pin(&self) -> ViewPin {
        self.pin
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
}
/// Sole local owner of the one-shot Menu. Views get cloneable inert choices,
/// not authority to apply them. Host validates actual current input receipt.
static NEXT_MENU_OWNER: AtomicU64 = AtomicU64::new(1);
pub struct MenuOwner {
    owner: u64,
    high: u64,
    active: Option<(MenuTicket, Menu)>,
}
impl Default for MenuOwner {
    fn default() -> Self {
        let owner = NEXT_MENU_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            owner,
            high: 0,
            active: None,
        }
    }
}
impl MenuOwner {
    pub fn open(
        &mut self,
        frame: &Frame<'_>,
        model: &Model,
        entry: Option<&VerifiedEntry>,
        target: Target,
    ) -> Option<MenuPresentation> {
        if self.owner == 0 {
            return None;
        }
        let menu = project(frame, model, entry, target)?;
        let Some(next) = self.high.checked_add(1) else {
            self.active = None;
            return None;
        };
        self.high = next;
        let ticket = MenuTicket {
            owner: self.owner,
            serial: next,
        };
        let presentation = MenuPresentation {
            ticket,
            pin: menu.pin,
            target: menu.target.clone(),
            items: menu.items.clone(),
        };
        self.active = Some((ticket, menu));
        Some(presentation)
    }
    pub fn close(&mut self, ticket: MenuTicket, pin: ViewPin) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|(t, m)| *t == ticket && m.pin == pin)
        {
            self.active = None;
            true
        } else {
            false
        }
    }
    pub fn select(
        &mut self,
        ticket: MenuTicket,
        current: &Frame<'_>,
        model: &Model,
        entry: Option<&VerifiedEntry>,
        action: &Action,
    ) -> Option<Action> {
        if self.active.as_ref().is_none_or(|(t, _)| *t != ticket) {
            return None;
        }
        let (_, menu) = self.active.take()?;
        menu.select(current, model, entry, action)
    }
    pub fn invalidate(&mut self) {
        self.active = None;
    }
}
fn valid_frame(f: &Frame<'_>) -> bool {
    f.pin.context.authority != 0
        && f.pin.context.session != 0
        && f.pin.context.output != 0
        && f.pin.context_revision != 0
        && f.pin.catalog != 0
        && f.pin.frame != 0
        && f.visible.len() <= 4096
        && f.visible
            .iter()
            .all(|id| !id.is_empty() && id.len() <= 4096 && !id.chars().any(char::is_control))
        && f.visible.iter().collect::<BTreeSet<_>>().len() == f.visible.len()
}
fn row_in_frame(frame: &Frame<'_>, model: &Model, scope: &Scope, id: &str) -> Option<Row> {
    if frame.scope != scope || !frame.visible.iter().any(|v| v == id) {
        return None;
    }
    match scope {
        Scope::Root => model.visible_rows().into_iter().find(|r| r.id == id),
        Scope::Folder(parent) => {
            if model.filtered() {
                return None;
            }
            let row = model.row(parent)?;
            if !row.is_folder() {
                return None;
            }
            row.children
                .into_iter()
                .find(|r| !r.is_folder() && r.id == id)
        }
    }
}
fn add(items: &mut Vec<Item>, label: impl Into<String>, action: Action) {
    items.push(Item {
        label: label.into(),
        action,
    });
}
/// Same menu choices/order as source: Open, editable grouping when unfiltered,
/// Desktop links only for verified ordinary entries, and Classic favorites.
/// Destination labels are display only; actions carry exact stable IDs.
pub fn project(
    frame: &Frame<'_>,
    model: &Model,
    entry: Option<&VerifiedEntry>,
    target: Target,
) -> Option<Menu> {
    if !valid_frame(frame) {
        return None;
    }
    let mut items = Vec::new();
    match &target {
        Target::Categories => {
            if !frame.has_categories
                || !frame.categories_control_visible
                || frame.scope != &Scope::Root
            {
                return None;
            }
            for category in model.categories() {
                add(&mut items, category.clone(), Action::Category(category));
            }
        }
        Target::Item { scope, id } => {
            let row = row_in_frame(frame, model, scope, id)?;
            add(
                &mut items,
                "Open",
                Action::Open {
                    scope: scope.clone(),
                    id: id.clone(),
                },
            );
            if !model.filtered() {
                if row.is_folder() {
                    add(&mut items, "Rename", Action::Rename(id.clone()));
                    add(&mut items, "Ungroup", Action::Ungroup(id.clone()));
                } else {
                    if let Some(folder) = model.folder_of(id) {
                        add(
                            &mut items,
                            "Remove from Folder",
                            Action::RemoveFromFolder {
                                folder: folder.into(),
                                id: id.clone(),
                            },
                        );
                    } else {
                        add(&mut items, "New Folder", Action::CreateFolder(id.clone()));
                    }
                    for f in model
                        .ordered_rows()
                        .into_iter()
                        .filter(|r| r.is_folder() && model.folder_of(id) != Some(r.id.as_str()))
                    {
                        add(
                            &mut items,
                            format!("Move to Folder: {}", f.name),
                            Action::MoveTo {
                                id: id.clone(),
                                folder: f.id,
                            },
                        );
                    }
                }
            }
            if !row.is_folder() {
                if let Some(e) = entry.filter(|e| {
                    e.kind == EntryKind::Desktop && e.revision != 0 && model.app(id) == Some(&e.app)
                }) {
                    add(
                        &mut items,
                        "Send to Desktop",
                        Action::Desktop {
                            id: id.clone(),
                            entry_revision: e.revision,
                        },
                    );
                }
                if frame.has_categories {
                    let value = !model.is_favorite(id);
                    add(
                        &mut items,
                        if value {
                            "Add to Favorites"
                        } else {
                            "Remove from Favorites"
                        },
                        Action::Favorite {
                            id: id.clone(),
                            value,
                        },
                    );
                }
            }
        }
    }
    (!items.is_empty()).then_some(Menu {
        pin: frame.pin,
        target,
        items,
    })
}
#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
