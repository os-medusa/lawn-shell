// SPDX-License-Identifier: GPL-3.0-only
//! Static source glyph geometry from the pinned compositor's light CC artwork.
//! Original BSD notices are in the assets. No path resolution or URI loading.
use gpui::{AnyElement, IntoElement, Styled, px, svg};
use lawn_toolkit::ui::geometry::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Dark,
    DoNotDisturb,
    Camera,
    Microphone,
    Bluetooth,
    Ethernet,
    Previous,
    Play,
    Pause,
    Next,
    Volume,
    Muted,
    Brightness,
}
impl Glyph {
    pub const ALL: [Self; 13] = [
        Self::Dark,
        Self::DoNotDisturb,
        Self::Camera,
        Self::Microphone,
        Self::Bluetooth,
        Self::Ethernet,
        Self::Previous,
        Self::Play,
        Self::Pause,
        Self::Next,
        Self::Volume,
        Self::Muted,
        Self::Brightness,
    ];
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Dark => include_bytes!("icons/dark-mode.svg"),
            Self::DoNotDisturb => include_bytes!("icons/do-not-disturb.svg"),
            Self::Camera => include_bytes!("icons/camera.svg"),
            Self::Microphone => include_bytes!("icons/microphone.svg"),
            Self::Bluetooth => include_bytes!("icons/bluetooth-symbolic.svg"),
            Self::Ethernet => include_bytes!("icons/network-wired-symbolic.svg"),
            Self::Previous => include_bytes!("icons/media-skip-backward-symbolic.svg"),
            Self::Play => include_bytes!("icons/media-playback-start-symbolic.svg"),
            Self::Pause => include_bytes!("icons/media-playback-pause-symbolic.svg"),
            Self::Next => include_bytes!("icons/media-skip-forward-symbolic.svg"),
            Self::Volume => include_bytes!("icons/audio-volume-high-symbolic.svg"),
            Self::Muted => include_bytes!("icons/audio-volume-muted-symbolic.svg"),
            Self::Brightness => include_bytes!("icons/brightness.svg"),
        }
    }
    pub fn element(self, size: f32, color: Color) -> AnyElement {
        svg()
            .data(self.bytes())
            .size(px(size))
            .text_color(gpui::Rgba::from(color))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_source_shapes_use_semantic_ink_and_no_external_resource() {
        for glyph in Glyph::ALL {
            let s = std::str::from_utf8(glyph.bytes()).unwrap();
            assert!(s.contains("viewBox=\"0 0 16 16\""));
            assert!(s.contains("currentColor"));
            assert!(s.contains("Original Copyright 2026 Reion Wong"));
            for denied in [
                "<image",
                "<script",
                "<foreignObject",
                "href=",
                "url(",
                "onload=",
                "fill=\"#",
            ] {
                assert!(!s.contains(denied), "{glyph:?} contains {denied}");
            }
        }
    }
}
