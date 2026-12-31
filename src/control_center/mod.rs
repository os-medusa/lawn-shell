// SPDX-License-Identifier: GPL-3.0-only
//! Internal Control Center projections adapted from Lawn Compositor 3b2dad0c.
//! The shared Lawn Shell host owns observation, execution and presentation.
//! No connection, renderer, privileged helper or independent event loop here.
pub mod layout;
pub mod projection;
pub mod state;

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
