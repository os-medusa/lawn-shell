// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::clipboard_history::{
    content::{ClipboardPayload, DEFAULT_LIMIT},
    image_preview::load_preview,
    store::ClipboardStore,
};
use lawn_toolkit::base::file::TemporaryDirectory;

fn pane() -> PreviewBox {
    PreviewBox::new(333, 360).unwrap()
}
fn png(rgb: [u8; 3]) -> ClipboardPayload {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, 2, 2);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgb.repeat(4)).unwrap();
    }
    vec![(b"image/png".to_vec(), output)]
}
fn images() -> (
    TemporaryDirectory,
    ClipboardStore,
    ClipboardEntry,
    ClipboardEntry,
) {
    let tmp = TemporaryDirectory::new().unwrap();
    let mut store = ClipboardStore::open(tmp.path().join("history"), DEFAULT_LIMIT).unwrap();
    store.add(&png([20, 40, 60]), Some(1)).unwrap();
    store.add(&png([80, 100, 120]), Some(2)).unwrap();
    let a = store.entries()[0].clone();
    let b = store.entries()[1].clone();
    (tmp, store, a, b)
}
#[test]
fn one_job_retired_across_context_aba_and_wrong_reply_cannot_unlock() {
    let (_tmp, store, a, b) = images();
    let generation = store.generation();
    let mut q = PreviewQueue::default();
    assert!(q.bind(1, 1, generation, Some(&a), &[&a, &b], pane()));
    let old = q.request_selected().unwrap();
    assert_eq!(old.key(), a.key);
    assert!(q.request_visible(&b.key).is_none());
    let old_pixels = load_preview(&store, old.clone()).unwrap();
    assert!(q.bind(1, 2, generation, Some(&b), &[&a, &b], pane()));
    assert!(q.bind(1, 3, generation, Some(&a), &[&a, &b], pane()));
    let wrong = PreviewRequest::new(1, old.serial() + 1, 3, generation, &a.key, pane()).unwrap();
    assert_eq!(q.complete(&wrong, Ok(None)), Completion::Unrelated);
    assert!(q.request_selected().is_none());
    assert_eq!(q.complete(&old, Ok(old_pixels)), Completion::Retired);
    assert!(q.selected().is_none());
    let fresh = q.request_selected().unwrap();
    assert_ne!(fresh.serial(), old.serial());
    assert_eq!(fresh.view_revision(), 3);
    let pixels = load_preview(&store, fresh.clone()).unwrap();
    assert_eq!(q.complete(&fresh, Ok(pixels)), Completion::Ready);
    assert_eq!(q.selected().unwrap().request(), &fresh);
    assert!(q.request_selected().is_none());
    assert_eq!(q.complete(&fresh, Ok(None)), Completion::Unrelated);
}
#[test]
fn current_visible_thumbnails_only_prune_on_scroll_and_frame_retirement() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    assert!(q.bind(3, 5, g, Some(&a), &[&a, &b], pane()));
    // Selected detail has explicit priority over a thumbnail request.
    assert!(q.request_visible(&b.key).is_none());
    let selected = q.request_selected().unwrap();
    assert_eq!(
        q.complete(&selected, load_preview(&store, selected.clone())),
        Completion::Ready
    );
    let thumb = q.request_visible(&b.key).unwrap();
    assert_eq!(thumb.pane(), PreviewBox::new(48, 48).unwrap());
    assert_eq!(
        q.complete(&thumb, load_preview(&store, thumb.clone())),
        Completion::Ready
    );
    assert!(q.thumbnail(&b.key).is_some());
    assert!(q.thumbnail(&a.key).is_some());
    assert!(q.bind(3, 5, g, Some(&a), &[&a], pane()));
    assert!(q.thumbnail(&b.key).is_none());
    assert!(q.request_visible(&b.key).is_none());
    assert!(q.selected().is_some());
    // Scroll the selected row out, then back into the same exact projection.
    // Its retained full preview can supply the already verified thumbnail.
    assert!(q.bind(3, 5, g, Some(&a), &[&b], pane()));
    assert!(q.thumbnail(&a.key).is_none());
    assert_eq!(q.selected().unwrap().request(), &selected);
    assert!(q.bind(3, 5, g, Some(&a), &[&a, &b], pane()));
    assert!(q.thumbnail(&a.key).is_some());
    assert_eq!(q.selected().unwrap().request(), &selected);
    assert!(q.request_selected().is_none());
    assert!(q.request_visible(&a.key).is_none());
    assert!(!q.in_flight());
    assert!(q.bind(4, 6, g, Some(&a), &[&a], pane()));
    assert!(q.thumbnail(&a.key).is_none());
    assert!(q.selected().is_none());
    let pending = q.request_selected().unwrap();
    q.revoke();
    assert!(q.request_selected().is_none());
    assert!(q.bind(5, 7, g, Some(&a), &[&a], pane()));
    assert!(q.request_selected().is_none());
    assert_eq!(
        q.complete(&pending, load_preview(&store, pending.clone())),
        Completion::Retired
    );
    assert!(q.request_selected().is_some());
}
#[test]
fn selected_preview_loaded_offscreen_supplies_only_current_visible_thumbnail() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    assert!(q.bind(1, 1, g, Some(&a), &[&b], pane()));
    let selected = q.request_selected().unwrap();
    assert_eq!(
        q.complete(&selected, load_preview(&store, selected.clone())),
        Completion::Ready
    );
    assert!(q.thumbnail(&a.key).is_none());
    assert!(q.bind(1, 1, g, Some(&a), &[&a, &b], pane()));
    assert_eq!(q.selected().unwrap().request(), &selected);
    let restored = q.thumbnail(&a.key).unwrap();
    let retained = q.selected().unwrap().thumbnail();
    assert_eq!(
        (restored.width(), restored.height()),
        (retained.width(), retained.height())
    );
    assert!(q.request_selected().is_none());
    assert!(q.request_visible(&a.key).is_none());
    assert!(!q.in_flight());

    // Once the selected identity/revision changes, its old detail cannot
    // repopulate a pruned thumbnail, even if the row becomes visible again.
    assert!(q.bind(1, 2, g, Some(&b), &[&b], pane()));
    assert!(q.selected().is_none());
    assert!(q.thumbnail(&a.key).is_none());
    assert!(q.bind(1, 2, g, Some(&b), &[&a, &b], pane()));
    assert!(q.thumbnail(&a.key).is_none());
    // A fresh configured frame is not the previous one, even with the same
    // selected key and storage generation.
    assert!(q.bind(2, 3, g, Some(&a), &[&a], pane()));
    assert!(q.selected().is_none());
    assert!(q.thumbnail(&a.key).is_none());
    assert!(!q.in_flight());
    let fresh = q.request_selected().unwrap();
    assert_eq!(
        q.complete(&fresh, load_preview(&store, fresh.clone())),
        Completion::Ready
    );
    // A new store generation invalidates both assets before any new work.
    assert!(q.bind(2, 4, g + 1, Some(&a), &[&a], pane()));
    assert!(q.selected().is_none());
    assert!(q.thumbnail(&a.key).is_none());
    assert!(!q.in_flight());
}
#[test]
fn malformed_same_revision_unknown_and_terminal_error_never_replay() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    assert!(q.bind(1, 1, g, Some(&a), &[&a, &b], pane()));
    let r = q.request_selected().unwrap();
    assert_eq!(q.complete(&r, Ok(None)), Completion::Unavailable);
    assert!(q.request_selected().is_none());
    assert!(q.bind(1, 1, g, Some(&a), &[&a, &b], pane()));
    assert!(q.request_selected().is_none());
    // Same frame/revision cannot silently change selected target.
    assert!(!q.bind(1, 1, g, Some(&b), &[&a, &b], pane()));
    assert!(q.request_selected().is_none());
    assert!(!q.bind(1, 2, g, Some(&b), &[&a, &b], pane()));
    assert!(q.bind(2, 3, g, Some(&b), &[&a, &b], pane()));
    let r = q.request_selected().unwrap();
    assert_eq!(
        q.complete(&r, Err(io::Error::other("fixture failure"))),
        Completion::Faulted
    );
    assert!(!q.bind(2, 4, g, Some(&b), &[&a, &b], pane()));
    assert!(q.bind(3, 5, g, Some(&b), &[&a, &b], pane()));
    assert!(q.request_selected().is_some());
}
#[test]
fn visible_and_selected_metadata_bounded_before_copy_no_invalid_authority() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    assert!(!q.bind(1, 1, g, Some(&a), &[&a; MAX_VISIBLE_ROWS + 1], pane()));
    assert!(!q.bind(2, 1, g, Some(&a), &[&a, &a], pane()));
    let malformed = ClipboardEntry {
        key: "../unsafe".into(),
        ..a.clone()
    };
    assert!(!q.bind(3, 1, g, Some(&malformed), &[&b], pane()));
    assert!(q.bind(4, 1, g, None, &[&b], pane()));
    assert!(q.request_visible(&a.key).is_none());
    let thumb = q.request_visible(&b.key).unwrap();
    assert!(q.request_visible(&b.key).is_none());
    assert!(q.bind(4, 1, g, None, &[], pane()));
    assert!(q.bind(4, 1, g, None, &[&b], pane()));
    assert_eq!(
        q.complete(&thumb, load_preview(&store, thumb.clone())),
        Completion::Retired
    );
    assert!(q.thumbnail(&b.key).is_none());
}

#[test]
fn exact_cancel_ack_and_conflicting_selected_metadata_fail_closed() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    let conflict = ClipboardEntry {
        text: "different metadata".into(),
        ..a.clone()
    };
    assert!(!q.bind(1, 1, g, Some(&conflict), &[&a], pane()));
    assert!(q.bind(2, 1, g, Some(&a), &[&a, &b], pane()));
    let pending = q.request_selected().unwrap();
    let wrong = PreviewRequest::new(2, pending.serial() + 1, 1, g, &a.key, pane()).unwrap();
    q.revoke();
    assert_eq!(q.cancelled(&wrong), Completion::Unrelated);
    assert!(q.in_flight());
    assert!(q.bind(3, 2, g, Some(&b), &[&b], pane()));
    assert!(q.request_selected().is_none());
    assert_eq!(q.cancelled(&pending), Completion::Retired);
    let current = q.request_selected().unwrap();
    assert_eq!(q.cancelled(&current), Completion::Unavailable);
    assert!(!q.in_flight());
    assert!(q.request_selected().is_none());
}

#[test]
fn local_projection_retirement_hides_all_assets_and_denies_old_revision_before_draw() {
    let (_tmp, store, a, b) = images();
    let g = store.generation();
    let mut q = PreviewQueue::default();
    assert!(q.bind(1, 1, g, Some(&a), &[&a, &b], pane()));
    let selected = q.request_selected().unwrap();
    assert_eq!(
        q.complete(&selected, load_preview(&store, selected.clone())),
        Completion::Ready
    );
    let pending = q.request_visible(&b.key).unwrap();
    assert!(q.matches_scope(1, 1, g));
    assert!(q.thumbnail(&a.key).is_some());
    q.retire_projection();
    assert!(!q.matches_scope(1, 1, g));
    assert!(q.thumbnail(&a.key).is_none());
    assert!(q.selected().is_none());
    assert!(!q.bind(1, 1, g, Some(&a), &[&a, &b], pane()));
    assert!(q.request_selected().is_none());
    assert!(q.bind(1, 2, g, Some(&b), &[&a, &b], pane()));
    assert!(q.matches_scope(1, 2, g));
    assert!(q.thumbnail(&a.key).is_some());
    assert!(q.selected().is_none());
    assert_eq!(
        q.complete(&pending, load_preview(&store, pending.clone())),
        Completion::Retired
    );
    assert!(q.request_selected().is_some());
}
