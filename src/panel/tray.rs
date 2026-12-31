// SPDX-License-Identifier: GPL-3.0-only
// Source semantics: lawn-panel 0df756f44a76d6649207ac0d00cee4740ded09c2
// src/tray.rs (MIT, Copyright (c) 2026 Medusa OS contributors).
//! Bounded SNI projection from the shared authenticated observer, never a
//! watcher, D-Bus endpoint, icon loader or input authority. Preserve source
//! registration order; hide Passive and unknown status before exposing rows.
//! Source's nearest-32px pixmap and attention fallback, straight RGBA only.
use super::model::{MAX_TRAY, TrayItem, TrayKey, valid_text};
use std::collections::BTreeSet;

const MAX_SIDE: usize = 512;
const MAX_PIXMAPS: usize = 16;
const MAX_ITEM_BYTES: usize = 4 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

/// Already decoded bounded transport bytes. These limits avoid extra
/// allocation/decoding here; the host must bound transport allocation too.
#[derive(Clone, Copy)]
pub struct RawPixmap<'a> {
    pub width: i32,
    pub height: i32,
    pub argb: &'a [u8],
}
/// `key` is supplied by the trusted observer's exact unique-owner binding,
/// not derived from title, SNI Id, icon data or path. Strings are inert.
pub struct Observation<'a> {
    pub key: TrayKey,
    pub title: &'a str,
    pub id: &'a str,
    pub status: &'a str,
    pub icon_name: &'a str,
    pub attention_icon_name: &'a str,
    pub icons: &'a [RawPixmap<'a>],
    pub attention_icons: &'a [RawPixmap<'a>],
}
#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Active,
    NeedsAttention,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA (not premultiplied), network-order ARGB converted once.
    pub rgba: Vec<u8>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Presented {
    pub row: TrayItem,
    pub status: Status,
    /// Inert safe icon name; not a path, URI or lookup permission.
    pub icon_name: Option<String>,
    pub pixmap: Option<Pixmap>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ProjectionError {
    DuplicateOrInvalidKey,
    Capacity,
}
fn safe_icon(name: &str) -> Option<&str> {
    (valid_text(name) && !name.contains(['/', '\\', ':']) && !matches!(name, "." | ".."))
        .then_some(name)
}
fn checked_size(px: &RawPixmap<'_>) -> Option<(usize, usize)> {
    let w = usize::try_from(px.width).ok()?;
    let h = usize::try_from(px.height).ok()?;
    if w == 0
        || h == 0
        || w > MAX_SIDE
        || h > MAX_SIDE
        || w.checked_mul(h)?.checked_mul(4)? != px.argb.len()
    {
        return None;
    }
    Some((w, h))
}
fn best_pixmap(raw: &[RawPixmap<'_>]) -> Option<Pixmap> {
    let (w, h, px) = raw
        .iter()
        .filter_map(|px| {
            let (w, h) = checked_size(px)?;
            Some((w, h, px))
        })
        .min_by_key(|(w, h, _)| (w.max(h).abs_diff(32), w * h))?;
    let mut rgba = px.argb.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.rotate_left(1);
    }
    Some(Pixmap {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}
/// Produce only visible source rows. A malformed/duplicate identity or
/// over-cap observation is rejected as a whole; host must withdraw old
/// projection on error, not silently retain stale tray targets. Invalid
/// status/title are omitted as unreadable; invalid optional imagery is inert.
/// Host uses returned row keys with the current PanelModel revision and
/// binds the visual metadata to that same configured frame before display.
pub fn project(items: &[Observation<'_>]) -> Result<Vec<Presented>, ProjectionError> {
    if items.len() > MAX_TRAY {
        return Err(ProjectionError::Capacity);
    }
    let mut keys = BTreeSet::new();
    let mut total = 0usize;
    // Validate whole batch prior to allocating any pixel projection.
    for item in items {
        if item.key.service_epoch == 0 || item.key.binding == 0 || !keys.insert(item.key) {
            return Err(ProjectionError::DuplicateOrInvalidKey);
        }
        if item.icons.len().saturating_add(item.attention_icons.len()) > MAX_PIXMAPS {
            return Err(ProjectionError::Capacity);
        }
        let bytes = item
            .icons
            .iter()
            .chain(item.attention_icons)
            .try_fold(0usize, |sum, px| sum.checked_add(px.argb.len()))
            .ok_or(ProjectionError::Capacity)?;
        if bytes > MAX_ITEM_BYTES {
            return Err(ProjectionError::Capacity);
        }
        total = total
            .checked_add(bytes)
            .filter(|n| *n <= MAX_SNAPSHOT_BYTES)
            .ok_or(ProjectionError::Capacity)?;
    }
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let status = match item.status {
            "Active" => Status::Active,
            "NeedsAttention" => Status::NeedsAttention,
            _ => continue,
        };
        let title = if item.title.is_empty() {
            item.id
        } else {
            item.title
        };
        if !valid_text(title) {
            continue;
        }
        let attention = status == Status::NeedsAttention;
        let icon_name = if attention {
            safe_icon(item.attention_icon_name)
        } else {
            None
        }
        .or_else(|| safe_icon(item.icon_name))
        .map(str::to_owned);
        let pixmap = if attention {
            best_pixmap(item.attention_icons)
        } else {
            None
        }
        .or_else(|| best_pixmap(item.icons));
        rows.push(Presented {
            row: TrayItem {
                key: item.key,
                name: title.to_owned(),
            },
            status,
            icon_name,
            pixmap,
        });
    }
    Ok(rows)
}
#[cfg(test)]
#[path = "tray_tests.rs"]
mod tests;
