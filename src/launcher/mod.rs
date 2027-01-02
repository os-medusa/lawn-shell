// SPDX-License-Identifier: GPL-3.0-only
//! Internal launcher module; no standalone process/event loop or window authority.
//! Pure source-derived model, geometry, and interaction state are kept independent
//! of the shared Toolkit renderer and verified desktop activation adapter.
//! Source: os-medusa/lawn-launcher 543924e46a8a50b5faa59fe6758534d07fefe81b;
//! original Cutefish BSD-3-Clause terms retained in LICENSES/Cutefish-BSD-3-Clause.txt.
#[cfg(feature = "gui")]
mod category;
pub mod config;
pub mod drag;
pub mod folder;
pub mod indicator;
pub mod launch;
pub mod metrics;
pub mod model;
pub mod navigation;
#[cfg(feature = "gui")]
pub mod view;

pub mod menu;

pub mod drag_session;

pub mod cell_motion;
pub mod motion;

pub mod locale;

pub mod wheel;

pub mod rename;

pub mod search;

pub mod window_lifecycle;
