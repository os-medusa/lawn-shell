// SPDX-License-Identifier: GPL-3.0-only
//! Layout adapted from lawn-compositor 3b2dad0c87e13a240acd3f4da1e8bd651538a321
//! src/shell/notification/notification_popups.rs (GPL-3.0-only).
pub const CARD_WIDTH: u32 = 360;
pub const EDGE: u32 = 8;
pub const GAP: u32 = 10;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admission {
    pub session_epoch: u64,
    pub output_epoch: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BannerKey {
    pub id: u32,
    pub generation: u64,
}
#[derive(Debug, Eq, PartialEq)]
pub struct Stack {
    pub admission: Admission,
    pub width: u32,
    pub height: u32,
    pub cards: Vec<(BannerKey, u32, u32)>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActionPin {
    pub admission: Admission,
    pub banner: BannerKey,
}
pub fn is_current(active: Option<Admission>, rendered: Admission) -> bool {
    active == Some(rendered)
}
impl ActionPin {
    pub fn matches(self, active: Option<Admission>, current_generation: Option<u64>) -> bool {
        is_current(active, self.admission) && current_generation == Some(self.banner.generation)
    }
}
/// Measured real logical card heights in newest-first order; no guessed text metrics.
/// Positions are local to this layer surface, margins are compositor-managed.
pub fn layout(
    active: Option<Admission>,
    output_width: u32,
    output_height: u32,
    measured: &[(BannerKey, u32)],
) -> Option<Stack> {
    let admission = active?;
    if output_width < CARD_WIDTH + 2 * EDGE || measured.is_empty() {
        return None;
    }
    let usable = output_height.checked_sub(2 * EDGE)?;
    let limit = ((u64::from(output_height) * 3 / 5) as u32)
        .saturating_sub(EDGE)
        .min(usable);
    let mut cards = Vec::new();
    let mut height = 0u32;
    for &(key, h) in measured.iter().take(5) {
        if h == 0 || h > usable {
            if cards.is_empty() {
                return None;
            } else {
                continue;
            }
        }
        let Some(y) = (if cards.is_empty() {
            Some(0)
        } else {
            height.checked_add(GAP)
        }) else {
            break;
        };
        let Some(end) = y.checked_add(h) else {
            break;
        };
        if end > usable || (!cards.is_empty() && end > limit) {
            continue;
        }
        cards.push((key, y, h));
        height = end;
    }
    (!cards.is_empty()).then_some(Stack {
        admission,
        width: CARD_WIDTH,
        height,
        cards,
    })
}

#[cfg(feature = "gui")]
pub mod native {
    use gpui::{
        Bounds, DisplayId, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
        layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
        point, px, size,
    };
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum SurfaceKind {
        Banners,
        Centre,
    }
    pub fn options(kind: SurfaceKind, display: DisplayId, w: u32, h: u32) -> Option<WindowOptions> {
        if w == 0 || h == 0 {
            return None;
        }
        let centre = kind == SurfaceKind::Centre;
        Some(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(w as f32), px(h as f32)),
            })),
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::LayerShell(LayerShellOptions {
                namespace: if centre {
                    "lawn-shell-notification-centre"
                } else {
                    "lawn-shell-notification-banners"
                }
                .to_owned(),
                layer: Layer::Top,
                anchor: Anchor::TOP | Anchor::RIGHT,
                exclusive_zone: Some(px(0.)),
                exclusive_edge: None,
                margin: Some((px(8.), px(8.), px(8.), px(8.))),
                keyboard_interactivity: if centre {
                    KeyboardInteractivity::OnDemand
                } else {
                    KeyboardInteractivity::None
                },
            }),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: Some(display),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("lawn-shell".into()),
            ..Default::default()
        })
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn true_layer_shell_non_reserving_role() {
            for (kind, keyboard) in [
                (SurfaceKind::Banners, KeyboardInteractivity::None),
                (SurfaceKind::Centre, KeyboardInteractivity::OnDemand),
            ] {
                let options = options(kind, DisplayId::new(42), 360, 240).unwrap();
                assert_eq!(options.display_id, Some(DisplayId::new(42)));
                assert!(!options.focus);
                assert!(options.titlebar.is_none());
                let WindowKind::LayerShell(layer) = options.kind else {
                    panic!("ordinary toplevel forbidden")
                };
                assert_eq!(layer.anchor, Anchor::TOP | Anchor::RIGHT);
                assert_eq!(layer.exclusive_zone, Some(px(0.)));
                assert_eq!(layer.keyboard_interactivity, keyboard);
            }
            assert!(options(SurfaceKind::Banners, DisplayId::new(42), 0, 240).is_none());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key(id: u32) -> BannerKey {
        BannerKey { id, generation: 1 }
    }
    fn lease() -> Admission {
        Admission {
            session_epoch: 7,
            output_epoch: 4,
        }
    }
    #[test]
    fn unknown_or_stale_admission_has_no_geometry() {
        assert!(layout(None, 400, 800, &[(key(1), 100)]).is_none());
        assert!(!is_current(
            Some(lease()),
            Admission {
                session_epoch: 6,
                output_epoch: 4
            }
        ));
        assert!(!is_current(
            Some(lease()),
            Admission {
                session_epoch: 7,
                output_epoch: 3
            }
        ));
    }
    #[test]
    fn newest_first_measured_stack_within_sixty_percent() {
        let p = layout(
            Some(lease()),
            1000,
            500,
            &[(key(3), 110), (key(2), 100), (key(1), 100)],
        )
        .unwrap();
        assert_eq!(p.height, 220);
        assert_eq!(p.cards, vec![(key(3), 0, 110), (key(2), 120, 100)]);
    }
    #[test]
    fn first_card_may_exceed_sixty_percent_but_never_clip() {
        assert!(layout(Some(lease()), 500, 400, &[(key(1), 385)]).is_none());
        assert_eq!(
            layout(Some(lease()), 500, 400, &[(key(1), 300), (key(2), 30)])
                .unwrap()
                .height,
            300
        );
    }
    #[test]
    fn narrow_output_and_empty_are_hidden() {
        assert!(layout(Some(lease()), 375, 800, &[(key(1), 80)]).is_none());
        assert!(layout(Some(lease()), 500, 800, &[]).is_none());
    }
    #[test]
    fn stale_actions_rejected_after_lock_and_replacement() {
        let rendered = ActionPin {
            admission: lease(),
            banner: key(1),
        };
        assert!(rendered.matches(Some(lease()), Some(1)));
        assert!(!rendered.matches(None, Some(1)));
        assert!(!rendered.matches(
            Some(Admission {
                session_epoch: 8,
                output_epoch: 4
            }),
            Some(1)
        ));
        assert!(!rendered.matches(Some(lease()), Some(2)));
    }
}

use super::model::Notification;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentreEntry {
    Header {
        key: String,
        rows: Vec<usize>,
    },
    Row {
        index: usize,
        key: String,
        hidden: usize,
        expanded: bool,
    },
}

pub fn centre_entries(history: &[Notification], expanded: &BTreeSet<String>) -> Vec<CentreEntry> {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, note) in history.iter().enumerate() {
        groups.entry(note.group_key()).or_default().push(index);
    }
    let mut entries = Vec::new();
    for (index, note) in history.iter().enumerate() {
        let key = note.group_key();
        let rows = &groups[&key];
        let lead = rows.first() == Some(&index);
        let open = rows.len() > 1 && expanded.contains(&key);
        if lead && open {
            entries.push(CentreEntry::Header {
                key: key.clone(),
                rows: rows.clone(),
            });
        }
        if lead || open {
            entries.push(CentreEntry::Row {
                index,
                key,
                hidden: if lead && !open { rows.len() - 1 } else { 0 },
                expanded: open,
            });
        }
    }
    entries
}

/// A renderer must retain an exact committed configuration plus visible-card
/// membership. A scene reflow invalidates callbacks even if the note and
/// session/output epochs were unchanged. This proves local freshness only,
/// never compositor or session authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramePin {
    pub admission: Admission,
    pub frame_epoch: u64,
}

impl FramePin {
    pub fn matches(self, active: Option<Self>, visible: &[BannerKey], clicked: BannerKey) -> bool {
        active == Some(self) && visible.contains(&clicked)
    }
}

#[cfg(test)]
mod centre_tests {
    use super::*;
    fn note(app: &str) -> Notification {
        Notification {
            app_name: app.into(),
            ..Default::default()
        }
    }
    #[test]
    fn collapsed_latest_lead_only_and_exact_group_indices() {
        let h = [note("Mail"), note("Browser"), note("mail")];
        let rows = centre_entries(&h, &BTreeSet::new());
        assert_eq!(
            rows,
            vec![
                CentreEntry::Row {
                    index: 0,
                    key: "mail".into(),
                    hidden: 1,
                    expanded: false
                },
                CentreEntry::Row {
                    index: 1,
                    key: "browser".into(),
                    hidden: 0,
                    expanded: false
                },
            ]
        );
        let rows = centre_entries(&h, &BTreeSet::from(["mail".into()]));
        assert_eq!(
            rows,
            vec![
                CentreEntry::Header {
                    key: "mail".into(),
                    rows: vec![0, 2]
                },
                CentreEntry::Row {
                    index: 0,
                    key: "mail".into(),
                    hidden: 0,
                    expanded: true
                },
                CentreEntry::Row {
                    index: 1,
                    key: "browser".into(),
                    hidden: 0,
                    expanded: false
                },
                CentreEntry::Row {
                    index: 2,
                    key: "mail".into(),
                    hidden: 0,
                    expanded: true
                },
            ]
        );
    }
    #[test]
    fn delayed_click_after_reflow_or_hidden_card_is_rejected() {
        let admission = Admission {
            session_epoch: 7,
            output_epoch: 4,
        };
        let old = FramePin {
            admission,
            frame_epoch: 12,
        };
        let current = FramePin {
            admission,
            frame_epoch: 13,
        };
        let card = BannerKey {
            id: 1,
            generation: 2,
        };
        assert!(old.matches(Some(old), &[card], card));
        assert!(!old.matches(Some(current), &[card], card));
        assert!(!current.matches(Some(current), &[], card));
        assert!(!current.matches(None, &[card], card));
    }
}
