//! The maps on disk: synced creator maps and imported custom maps, their
//! catalogue (shared with the matcher and the player) and gallery thumbnails.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use dbd_core::Catalog;
use dbd_core::catalog::{MapEntry, MapSource};
use dbd_core::ipc::{CommandError, Library, MAX_CUSTOM_IMAGE_BYTES, SyncSummary, thumb_key};
use dbd_services::fs::safe_join;
use dbd_services::photo_sync::list_map_files;
use futures::StreamExt;
use image::{DynamicImage, ImageFormat};
use tokio::sync::watch;

use crate::paths::AppPaths;

const THUMB_SIZE: u32 = 480;
const THUMB_WORKERS: usize = 4;
const MAX_CUSTOM_NAME: usize = 120;

#[derive(Debug)]
pub struct LibraryStore {
    paths: Arc<AppPaths>,
    catalog: Mutex<Arc<Catalog>>,
    tx: watch::Sender<Library>,
    /// Serialises disk changes (reload, import, delete).
    disk: tokio::sync::Mutex<()>,
}

impl LibraryStore {
    pub fn new(paths: Arc<AppPaths>) -> Self {
        Self {
            paths,
            catalog: Mutex::new(Arc::new(Catalog::default())),
            tx: watch::channel(Library::default()).0,
            disk: tokio::sync::Mutex::new(()),
        }
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        Arc::clone(&lock(&self.catalog))
    }

    pub fn snapshot(&self) -> Library {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Library> {
        self.tx.subscribe()
    }

    /// Absolute file of a catalogue entry.
    pub fn file_of(&self, entry: &MapEntry) -> Option<PathBuf> {
        let root = match entry.source {
            MapSource::Photo => &self.paths.photo,
            MapSource::Custom => &self.paths.custom,
        };
        safe_join(root, &entry.path).ok()
    }

    pub fn set_last_sync(&self, summary: SyncSummary) {
        self.tx.send_modify(|l| l.last_sync = Some(summary));
    }

    /// Re-reads both map folders and brings the thumbnails up to date, then
    /// publishes the catalogue: the gallery never asks for a thumbnail that
    /// is not written yet. `on_progress(done, total)` follows the thumbnails.
    pub async fn refresh(&self, on_progress: impl Fn(u32, u32)) {
        let _guard = self.disk.lock().await;
        self.reload_locked(false, on_progress).await;
    }

    async fn reload_locked(&self, custom_changed: bool, on_progress: impl Fn(u32, u32)) {
        let (custom, photos) = tokio::join!(list_map_files(&self.paths.custom), list_map_files(&self.paths.photo));
        let load_error = match (&custom, &photos) {
            (Err(e), _) | (_, Err(e)) => {
                tracing::error!(error = %e, "library: cannot read the map folders");
                Some(e.to_string())
            }
            _ => None,
        };
        let catalog = Arc::new(Catalog::new(custom.unwrap_or_default(), photos.unwrap_or_default()));
        let entries = catalog.entries().to_vec();
        self.build_thumbnails(&entries, on_progress).await;
        *lock(&self.catalog) = catalog;
        self.tx.send_modify(|l| {
            l.entries = entries;
            l.load_error = load_error;
            if custom_changed {
                l.custom_version += 1;
            }
        });
    }

    async fn build_thumbnails(&self, entries: &[MapEntry], on_progress: impl Fn(u32, u32)) {
        let jobs: Vec<(PathBuf, PathBuf)> = entries
            .iter()
            .filter_map(|e| Some((self.file_of(e)?, safe_join(&self.paths.thumbs, &thumb_key(e)).ok()?)))
            .collect();
        let wanted: HashSet<PathBuf> = jobs.iter().map(|(_, t)| t.clone()).collect();
        let stale: Vec<(PathBuf, PathBuf)> = jobs.into_iter().filter(|(s, t)| is_stale(s, t)).collect();
        let total = stale.len() as u32;
        if total > 0 {
            on_progress(0, total);
        }
        let mut done = 0;
        let mut results = futures::stream::iter(stale)
            .map(|(source, target)| tokio::task::spawn_blocking(move || write_thumbnail(&source, &target)))
            .buffer_unordered(THUMB_WORKERS);
        while let Some(result) = results.next().await {
            done += 1;
            match result {
                Ok(Err(e)) => tracing::warn!(error = %e, "library: thumbnail failed"),
                Err(e) => tracing::warn!(error = %e, "library: thumbnail task failed"),
                Ok(Ok(())) => {}
            }
            on_progress(done, total);
        }
        let thumbs = self.paths.thumbs.clone();
        let _ = tokio::task::spawn_blocking(move || remove_orphans(&thumbs, &wanted)).await;
    }

    /// Imports a custom map. The name becomes the file name (separators and
    /// dots replaced); an existing map of the same name is replaced.
    pub async fn add_custom(&self, name: &str, bytes: Vec<u8>) -> Result<MapEntry, CommandError> {
        let stem = custom_stem(name).ok_or_else(|| CommandError::invalid("name"))?;
        if bytes.len() > MAX_CUSTOM_IMAGE_BYTES {
            return Err(CommandError::TooLarge);
        }
        let format = image::guess_format(&bytes).map_err(|_| CommandError::NotAnImage)?;
        let extension = match format {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::WebP => "webp",
            ImageFormat::Gif => "gif",
            _ => return Err(CommandError::NotAnImage),
        };
        let probe = bytes.clone();
        tokio::task::spawn_blocking(move || image::load_from_memory_with_format(&probe, format))
            .await
            .map_err(CommandError::internal)?
            .map_err(|_| CommandError::NotAnImage)?;

        let _guard = self.disk.lock().await;
        let file_name = format!("{stem}.{extension}");
        let target = safe_join(&self.paths.custom, &file_name).map_err(|_| CommandError::invalid("name"))?;
        for other in ["png", "jpg", "webp", "gif"].into_iter().filter(|e| *e != extension) {
            if let Ok(old) = safe_join(&self.paths.custom, &format!("{stem}.{other}")) {
                let _ = tokio::fs::remove_file(old).await;
            }
        }
        dbd_services::fs::write_atomic(&target, &bytes)
            .await
            .map_err(CommandError::io)?;
        self.reload_locked(true, |_, _| {}).await;
        self.catalog()
            .entry_by_path(&format!("/{file_name}"))
            .cloned()
            .ok_or(CommandError::NotFound)
    }

    pub async fn delete_custom(&self, path: &str) -> Result<(), CommandError> {
        let _guard = self.disk.lock().await;
        let entry = self
            .catalog()
            .entry_by_path(path)
            .filter(|e| e.source == MapSource::Custom)
            .cloned()
            .ok_or(CommandError::NotFound)?;
        let file = self.file_of(&entry).ok_or(CommandError::NotFound)?;
        match tokio::fs::remove_file(&file).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CommandError::io(e)),
        }
        if let Ok(thumb) = safe_join(&self.paths.thumbs, &thumb_key(&entry)) {
            let _ = tokio::fs::remove_file(thumb).await;
        }
        self.reload_locked(true, |_, _| {}).await;
        Ok(())
    }

    /// Image of the overlay preview, generated once.
    pub fn preview_image(&self) -> Option<PathBuf> {
        let target = self.paths.cache.join("preview.png");
        if target.exists() {
            return Some(target);
        }
        match crate::preview::render().save_with_format(&target, ImageFormat::Png) {
            Ok(()) => Some(target),
            Err(e) => {
                tracing::warn!(error = %e, "library: cannot write the preview image");
                None
            }
        }
    }
}

/// `"My map/v2.final"` → `"My map v2 final"`; `None` when nothing is left.
fn custom_stem(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | '.' | '\0') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stem = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    (!stem.is_empty() && stem.chars().count() <= MAX_CUSTOM_NAME).then_some(stem)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn is_stale(source: &Path, thumb: &Path) -> bool {
    match (modified(source), modified(thumb)) {
        (Some(s), Some(t)) => s > t,
        _ => true,
    }
}

/// Opaque maps become JPEG (small), transparent ones lossless WebP; the
/// scheme sniffs the format, so the key does not carry it.
fn write_thumbnail(source: &Path, target: &Path) -> anyhow::Result<()> {
    let image = image::ImageReader::open(source)?.with_guessed_format()?.decode()?;
    let image = if image.width() > THUMB_SIZE || image.height() > THUMB_SIZE {
        image.resize(THUMB_SIZE, THUMB_SIZE, image::imageops::FilterType::CatmullRom)
    } else {
        image
    };
    let mut bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut bytes);
    if has_transparency(&image) {
        image
            .to_rgba8()
            .write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut cursor))?;
    } else {
        image
            .to_rgb8()
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, 85))?;
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    dbd_services::fs::write_atomic_blocking(target, &bytes)?;
    Ok(())
}

fn has_transparency(image: &DynamicImage) -> bool {
    image.color().has_alpha() && image.to_rgba8().pixels().any(|p| p.0[3] < 255)
}

fn remove_orphans(root: &Path, wanted: &HashSet<PathBuf>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(_) if !wanted.contains(&path) => {
                    let _ = std::fs::remove_file(&path);
                }
                _ => {}
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_names_become_flat_file_stems() {
        assert_eq!(custom_stem("My map/v2.final").as_deref(), Some("My map v2 final"));
        assert_eq!(custom_stem("  ..  "), None);
        assert_eq!(custom_stem("a\\b"), Some("a b".into()));
        assert_eq!(custom_stem(&"x".repeat(121)), None);
    }

    fn png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 10, 10, alpha]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn imports_thumbnails_and_deletes_custom_maps() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Arc::new(AppPaths::new(dir.path()));
        paths.create_dirs().unwrap();
        let store = LibraryStore::new(Arc::clone(&paths));
        store.refresh(|_, _| {}).await;
        assert_eq!(store.snapshot().entries, []);

        assert_eq!(
            store.add_custom("x", b"not an image".to_vec()).await,
            Err(CommandError::NotAnImage)
        );
        let entry = store
            .add_custom("Coal Tower (mine)", png(1000, 500, 255))
            .await
            .unwrap();
        assert_eq!(entry.path, "/Coal Tower (mine).png");
        assert_eq!(store.snapshot().custom_version, 1);
        let thumb = paths.thumbs.join("custom").join("Coal Tower (mine).png.thumb");
        let decoded = image::ImageReader::open(&thumb)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (480, 240));
        assert_eq!(
            image::guess_format(&std::fs::read(&thumb).unwrap()).unwrap(),
            ImageFormat::Jpeg
        );

        store.delete_custom(&entry.path).await.unwrap();
        assert_eq!(store.snapshot().entries, []);
        assert!(!thumb.exists());
        assert_eq!(store.delete_custom(&entry.path).await, Err(CommandError::NotFound));
    }

    #[tokio::test]
    async fn transparent_maps_get_webp_thumbnails_and_orphans_go() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Arc::new(AppPaths::new(dir.path()));
        paths.create_dirs().unwrap();
        let map = paths.photo.join("C").join("R").join("M.png");
        std::fs::create_dir_all(map.parent().unwrap()).unwrap();
        std::fs::write(&map, png(64, 64, 0)).unwrap();
        let orphan = paths.thumbs.join("photo").join("old.png.thumb");
        std::fs::create_dir_all(orphan.parent().unwrap()).unwrap();
        std::fs::write(&orphan, b"x").unwrap();

        let store = LibraryStore::new(Arc::clone(&paths));
        let calls = Mutex::new(Vec::new());
        store.refresh(|d, t| lock(&calls).push((d, t))).await;
        assert_eq!(store.snapshot().entries.len(), 1);
        let thumb = paths.thumbs.join("photo").join("C").join("R").join("M.png.thumb");
        assert_eq!(
            image::guess_format(&std::fs::read(&thumb).unwrap()).unwrap(),
            ImageFormat::WebP
        );
        assert!(!orphan.exists());
        assert_eq!(lock(&calls).last(), Some(&(1, 1)));

        lock(&calls).clear();
        store.refresh(|d, t| lock(&calls).push((d, t))).await;
        assert!(lock(&calls).is_empty(), "fresh thumbnails are not rebuilt");
    }
}
