// SPDX-License-Identifier: GPL-3.0-only
//! Immutable foreground projection of worker-verified cache images. Neither
//! this projection nor the view opens an application-supplied path or URI.
use super::{
    cache_image::{ImageRowPin, PinnedNotificationImages, VerifiedCacheImage},
    model::{HISTORY_LIMIT, MAX_BANNERS, Notification},
    presentation::{Admission, BannerKey},
};
use gpui::{App, Image, ImageFormat, RenderImage};
use std::sync::Arc;

const MAX_REF_BYTES: usize = 4096;
const MAX_SIDE: i32 = 132;

/// Only an already-authorized runtime issues a request and a fresh projection
/// epoch. It pins the model row and exact reference strings for comparison,
/// not for arbitrary file lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThumbnailRequest {
    admission: Admission,
    projection_epoch: u64,
    pin: ImageRowPin,
    icon_reference: String,
    image_reference: String,
}
impl ThumbnailRequest {
    fn new(
        admission: Admission,
        projection_epoch: u64,
        pin: ImageRowPin,
        note: &Notification,
    ) -> Option<Self> {
        if projection_epoch == 0
            || note.app_icon.len() > MAX_REF_BYTES
            || note.image.len() > MAX_REF_BYTES
        {
            return None;
        }
        Some(Self {
            admission,
            projection_epoch,
            pin,
            icon_reference: note.app_icon.clone(),
            image_reference: note.image.clone(),
        })
    }
    pub fn banner(
        admission: Admission,
        projection_epoch: u64,
        key: BannerKey,
        note: &Notification,
    ) -> Option<Self> {
        if key.id != note.id || key.id == 0 || key.generation == 0 {
            return None;
        }
        Self::new(
            admission,
            projection_epoch,
            ImageRowPin::Banner {
                id: key.id,
                generation: key.generation,
            },
            note,
        )
    }
    pub fn history(
        admission: Admission,
        projection_epoch: u64,
        generation: u64,
        index: usize,
        note: &Notification,
    ) -> Option<Self> {
        if index >= HISTORY_LIMIT || generation == u64::MAX {
            return None;
        }
        Self::new(
            admission,
            projection_epoch,
            ImageRowPin::History { generation, index },
            note,
        )
    }
    pub fn pin(&self) -> ImageRowPin {
        self.pin
    }
}

#[derive(Clone, Default)]
pub struct RowImages {
    pub icon: Option<Arc<RenderImage>>,
    pub thumbnail: Option<Arc<RenderImage>>,
}
struct Row {
    request: ThumbnailRequest,
    images: RowImages,
}

fn render_asset(
    asset: Option<VerifiedCacheImage>,
    expected: &str,
    cx: &App,
) -> Option<Arc<RenderImage>> {
    let asset = asset?;
    if expected.is_empty() {
        return None;
    }
    let bitmap = asset.bitmap();
    let (w, h) = (bitmap.width(), bitmap.height());
    if w <= 0 || w != h || w > MAX_SIDE {
        return None;
    }
    let image = Image::from_bytes(ImageFormat::Png, asset.normalized_png().to_vec())
        .to_image_data(cx.svg_renderer())
        .ok()?;
    let size = image.size(0);
    if image.frame_count() != 1 || i32::from(size.width) != w || i32::from(size.height) != h {
        return None;
    }
    Some(image)
}

/// At most five banners and 200 history rows, with up to two bounded 132²
/// images each. Each normalized image is decoded once for this projection;
/// the shared GPUI atlas owns the actual render resources.
pub struct ThumbnailBuilder {
    admission: Admission,
    projection_epoch: u64,
    history_generation: u64,
    rows: Vec<Row>,
}
impl ThumbnailBuilder {
    pub fn new(admission: Admission, projection_epoch: u64, history_generation: u64) -> Self {
        Self {
            admission,
            projection_epoch,
            history_generation,
            rows: Vec::new(),
        }
    }
    /// The runtime must supply a freshly computed current request, not echo
    /// the captured worker request. A valid returned pin without current
    /// session/output admission is not evidence of presentation authority.
    pub fn accept(
        &mut self,
        current: &ThumbnailRequest,
        original: &ThumbnailRequest,
        loaded: PinnedNotificationImages,
        cx: &App,
    ) -> bool {
        if current != original
            || current.admission != self.admission
            || current.projection_epoch != self.projection_epoch
            || current.pin != loaded.pin
            || current.icon_reference != loaded.icon_reference
            || current.image_reference != loaded.image_reference
            || self.rows.iter().any(|row| row.request.pin == current.pin)
        {
            return false;
        }
        match current.pin {
            ImageRowPin::Banner { .. } => {
                if self
                    .rows
                    .iter()
                    .filter(|row| matches!(row.request.pin, ImageRowPin::Banner { .. }))
                    .count()
                    >= MAX_BANNERS
                {
                    return false;
                }
            }
            ImageRowPin::History { generation, index } => {
                if generation != self.history_generation || index >= HISTORY_LIMIT {
                    return false;
                }
            }
        }
        let (icon, picture) = if !current.icon_reference.is_empty()
            && current.icon_reference == current.image_reference
        {
            let one = render_asset(loaded.icon.or(loaded.image), &current.icon_reference, cx);
            (one.clone(), one)
        } else {
            (
                render_asset(loaded.icon, &current.icon_reference, cx),
                render_asset(loaded.image, &current.image_reference, cx),
            )
        };
        // Cutefish promotes an inline image to the icon slot when no icon
        // is supplied. The model's original references remain untouched.
        let images = if current.icon_reference.is_empty() {
            RowImages {
                icon: picture,
                thumbnail: None,
            }
        } else {
            RowImages {
                icon,
                thumbnail: picture,
            }
        };
        self.rows.push(Row {
            request: original.clone(),
            images,
        });
        true
    }
    pub fn finish(self) -> ThumbnailSnapshot {
        ThumbnailSnapshot {
            admission: self.admission,
            projection_epoch: self.projection_epoch,
            history_generation: self.history_generation,
            rows: self.rows,
        }
    }
}

/// Bind one immutable snapshot to the frame used for both measurement and
/// rendering. Never swap in a late result just because its height matches.
pub struct ThumbnailSnapshot {
    admission: Admission,
    projection_epoch: u64,
    history_generation: u64,
    rows: Vec<Row>,
}
impl ThumbnailSnapshot {
    pub fn admission(&self) -> Admission {
        self.admission
    }
    pub fn projection_epoch(&self) -> u64 {
        self.projection_epoch
    }
    pub fn history_generation(&self) -> u64 {
        self.history_generation
    }
    fn lookup(
        &self,
        admission: Admission,
        pin: ImageRowPin,
        note: &Notification,
    ) -> Option<&RowImages> {
        if self.admission != admission {
            return None;
        }
        self.rows
            .iter()
            .find(|row| {
                row.request.pin == pin
                    && row.request.icon_reference == note.app_icon
                    && row.request.image_reference == note.image
            })
            .map(|row| &row.images)
    }
    pub fn banner(
        &self,
        admission: Admission,
        key: BannerKey,
        note: &Notification,
    ) -> Option<&RowImages> {
        if key.id != note.id {
            return None;
        }
        self.lookup(
            admission,
            ImageRowPin::Banner {
                id: key.id,
                generation: key.generation,
            },
            note,
        )
    }
    pub fn history(
        &self,
        admission: Admission,
        generation: u64,
        index: usize,
        note: &Notification,
    ) -> Option<&RowImages> {
        self.lookup(admission, ImageRowPin::History { generation, index }, note)
    }
    /// Retire unique old assets from the shared App after every old frame
    /// owner has released the snapshot; exclude images still shared by the
    /// replacement projection. There is no independent image renderer.
    pub fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        self.rows
            .iter()
            .flat_map(|row| row.images.icon.iter().chain(row.images.thumbnail.iter()))
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::super::cache_image::load_cache_image;
    use super::*;
    use gpui::TestAppContext;
    use std::{fs, os::unix::fs::PermissionsExt};
    fn admission(n: u64) -> Admission {
        Admission {
            session_epoch: n,
            output_epoch: 1,
        }
    }
    fn verified() -> (String, VerifiedCacheImage) {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = temp.path().join(format!(
            "{}.png",
            lawn_toolkit::base::uuid::Uuid::generate()
        ));
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[20u8, 40, 60].repeat(4)).unwrap();
            writer.finish().unwrap();
        }
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let pixels = load_cache_image(temp.path(), &path).unwrap().unwrap();
        let reference = path.to_str().unwrap().to_owned();
        drop(temp);
        (reference, pixels)
    }
    fn result(
        request: &ThumbnailRequest,
        icon: Option<VerifiedCacheImage>,
        image: Option<VerifiedCacheImage>,
    ) -> PinnedNotificationImages {
        PinnedNotificationImages {
            pin: request.pin,
            icon_reference: request.icon_reference.clone(),
            image_reference: request.image_reference.clone(),
            icon,
            image,
        }
    }
    #[gpui::test]
    fn normalized_pixels_and_exact_generation_refs(cx: &mut TestAppContext) {
        let (reference, pixels) = verified();
        cx.update(|app| {
            let note = Notification {
                id: 1,
                app_icon: "org.example".into(),
                image: reference.clone(),
                ..Default::default()
            };
            let key = BannerKey {
                id: 1,
                generation: 4,
            };
            let request = ThumbnailRequest::banner(admission(1), 7, key, &note).unwrap();
            let old = ThumbnailRequest::banner(admission(1), 6, key, &note).unwrap();
            let stale = ThumbnailRequest::banner(
                admission(1),
                7,
                BannerKey {
                    id: 1,
                    generation: 3,
                },
                &note,
            )
            .unwrap();
            let mut builder = ThumbnailBuilder::new(admission(1), 7, 9);
            assert!(!builder.accept(
                &request,
                &old,
                result(&old, None, Some(pixels.clone())),
                app
            ));
            assert!(!builder.accept(
                &request,
                &stale,
                result(&stale, None, Some(pixels.clone())),
                app
            ));
            assert!(builder.accept(
                &request,
                &request,
                result(&request, None, Some(pixels)),
                app
            ));
            let snapshot = builder.finish();
            let image = snapshot
                .banner(admission(1), key, &note)
                .unwrap()
                .thumbnail
                .as_ref()
                .unwrap();
            assert_eq!(image.frame_count(), 1);
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &[60, 40, 20, 255]);
            assert!(snapshot.banner(admission(2), key, &note).is_none());
            assert!(
                snapshot
                    .banner(
                        admission(1),
                        BannerKey {
                            id: 1,
                            generation: 5
                        },
                        &note
                    )
                    .is_none()
            );
            let changed = Notification {
                image: "unrelated".into(),
                ..note
            };
            assert!(snapshot.banner(admission(1), key, &changed).is_none());
        });
    }
    #[gpui::test]
    fn image_without_app_icon_promotes_to_icon_only_and_history_is_pinned(cx: &mut TestAppContext) {
        let (reference, pixels) = verified();
        cx.update(|app| {
            let note = Notification {
                image: reference,
                ..Default::default()
            };
            let request = ThumbnailRequest::history(admission(1), 7, 9, 0, &note).unwrap();
            let mut builder = ThumbnailBuilder::new(admission(1), 7, 9);
            assert!(builder.accept(
                &request,
                &request,
                result(&request, None, Some(pixels)),
                app
            ));
            let snapshot = builder.finish();
            let i = snapshot.history(admission(1), 9, 0, &note).unwrap();
            assert!(i.icon.is_some());
            assert!(i.thumbnail.is_none());
            assert!(snapshot.history(admission(1), 10, 0, &note).is_none());
            assert!(snapshot.history(admission(1), 9, 1, &note).is_none());
        });
    }
    #[gpui::test]
    fn row_budget_and_wrong_reference_fail_closed(cx: &mut TestAppContext) {
        let (reference, pixels) = verified();
        cx.update(|app| {
            let mut b = ThumbnailBuilder::new(admission(1), 7, 9);
            for id in 1..=MAX_BANNERS as u32 {
                let n = Notification {
                    id,
                    ..Default::default()
                };
                let r =
                    ThumbnailRequest::banner(admission(1), 7, BannerKey { id, generation: 1 }, &n)
                        .unwrap();
                assert!(b.accept(&r, &r, result(&r, None, None), app));
            }
            let n = Notification {
                id: 99,
                ..Default::default()
            };
            let r = ThumbnailRequest::banner(
                admission(1),
                7,
                BannerKey {
                    id: 99,
                    generation: 1,
                },
                &n,
            )
            .unwrap();
            assert!(!b.accept(&r, &r, result(&r, None, None), app));
            let note = Notification {
                app_icon: "org.example".into(),
                image: reference,
                ..Default::default()
            };
            let r = ThumbnailRequest::history(admission(1), 7, 9, 0, &note).unwrap();
            let mut wrong = result(&r, None, Some(pixels));
            wrong.image_reference = "wrong-reference".into();
            assert!(!b.accept(&r, &r, wrong, app));
            let s = b.finish();
            assert!(s.history(admission(1), 9, 0, &note).is_none());
            assert!(ThumbnailRequest::history(admission(1), 7, 9, HISTORY_LIMIT, &note).is_none());
            assert!(ThumbnailRequest::history(admission(1), 7, u64::MAX, 0, &note).is_none());
        });
    }
}
