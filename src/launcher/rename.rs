// SPDX-License-Identifier: GPL-3.0-only
//! Exact local Launcher folder rename draft. Source lawn-launcher
//! 543924e46a8a50b5faa59fe6758534d07fefe81b src/ui.rs::rename,
//! commit_rename_now, folder title. Source max64 scalar input, empty title
//! allowed by Model; explicit Apply/Cancel, not blur auto-commit.
//! No storage, process, native focus/capture or guessed folder identity.
use super::{
    launch::ViewPin,
    menu::Scope,
    model::{Folder, Model},
};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Ticket {
    owner: u64,
    serial: u64,
}
pub struct Frame<'a> {
    pub pin: ViewPin,
    pub scope: &'a Scope,
    pub visible: &'a [String],
    /// Host current actually presented folder title; no root/menu shortcut
    /// silently turns into rename. Root menu must first open exact folder.
    pub title_visible: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Presentation {
    ticket: Ticket,
    pin: ViewPin,
    folder: String,
    original: String,
    visible: Vec<String>,
}
impl Presentation {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }
    pub fn pin(&self) -> ViewPin {
        self.pin
    }
    pub fn folder(&self) -> &str {
        &self.folder
    }
    pub fn original(&self) -> &str {
        &self.original
    }
    pub fn visible(&self) -> &[String] {
        &self.visible
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Changed,
    Unchanged,
    Rejected,
    Stale,
}
struct Draft {
    presentation: Presentation,
    original: Folder,
}
pub struct RenameOwner {
    owner: u64,
    high: u64,
    active: Option<Draft>,
}
impl Default for RenameOwner {
    fn default() -> Self {
        let owner = NEXT_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .unwrap_or(0);
        Self {
            owner,
            high: 0,
            active: None,
        }
    }
}
fn current_folder<'a>(model: &'a Model, f: &Frame<'_>, folder: &str) -> Option<&'a Folder> {
    let p = f.pin;
    if p.context.authority == 0
        || p.context.session == 0
        || p.context.output == 0
        || p.context_revision == 0
        || p.catalog == 0
        || p.frame == 0
        || !f.title_visible
        || !matches!(f.scope,Scope::Folder(id) if id==folder)
        || model.filtered()
        || model.has_active_reorder()
        || f.visible.is_empty()
        || f.visible.len() > 4096
        || f.visible.iter().collect::<BTreeSet<_>>().len() != f.visible.len()
    {
        return None;
    }
    let stored = model.layout().folders.iter().find(|r| r.id == folder)?;
    // Bound the structural witness before cloning/expanding possibly dormant
    // children. Existing model state is never truncated or changed here.
    if stored.children.len() > 4096
        || stored
            .children
            .iter()
            .try_fold(0usize, |n, id| n.checked_add(id.len()))
            .is_none_or(|n| n > 1024 * 1024)
    {
        return None;
    }
    let row = model.row(folder)?;
    if !row.is_folder()
        || !f
            .visible
            .iter()
            .all(|id| row.children.iter().any(|child| &child.id == id))
    {
        return None;
    }
    Some(stored)
}
pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 4096 && name.chars().count() <= 64 && !name.chars().any(char::is_control)
}
impl RenameOwner {
    pub fn open(&mut self, model: &Model, frame: &Frame<'_>, folder: &str) -> Option<Presentation> {
        if self.owner == 0 {
            return None;
        }
        let original = current_folder(model, frame, folder)?.clone();
        let Some(serial) = self.high.checked_add(1) else {
            self.active = None;
            return None;
        };
        self.high = serial;
        let presentation = Presentation {
            ticket: Ticket {
                owner: self.owner,
                serial,
            },
            pin: frame.pin,
            folder: folder.into(),
            original: original.name.clone(),
            visible: frame.visible.to_vec(),
        };
        self.active = Some(Draft {
            presentation: presentation.clone(),
            original,
        });
        Some(presentation)
    }
    /// Exact one-shot current draft. Model side effects are local only.
    /// Invalid current confirmation consumes this draft, never another; host
    /// may open a fresh draft if user wants to correct it.
    pub fn apply(
        &mut self,
        model: &mut Model,
        frame: &Frame<'_>,
        ticket: Ticket,
        name: &str,
    ) -> Outcome {
        if self
            .active
            .as_ref()
            .is_none_or(|d| d.presentation.ticket != ticket)
        {
            return Outcome::Stale;
        }
        let Some(draft) = self.active.take() else {
            return Outcome::Stale;
        };
        let p = draft.presentation;
        if p.pin != frame.pin
            || frame.visible != p.visible
            || current_folder(model, frame, &p.folder) != Some(&draft.original)
        {
            return Outcome::Stale;
        }
        if !valid_name(name) {
            return Outcome::Rejected;
        }
        if name == p.original {
            return Outcome::Unchanged;
        }
        if model.rename_folder(&p.folder, name) {
            Outcome::Changed
        } else {
            Outcome::Rejected
        }
    }
    /// Host validates current rendered close intent and supplied original
    /// opened pin, as for stale-menu dismissal. No old ticket closes a new one.
    pub fn cancel(&mut self, ticket: Ticket, opened: ViewPin) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|d| d.presentation.ticket == ticket && d.presentation.pin == opened)
        {
            self.active = None;
            true
        } else {
            false
        }
    }
    pub fn invalidate(&mut self) {
        self.active = None;
    }
}
#[cfg(test)]
#[path = "rename_tests.rs"]
mod tests;
