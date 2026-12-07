//! Layout of the app data directory.

use std::io;
use std::path::{Path, PathBuf};

use dbd_core::assets::ImageKind;

#[derive(Debug, Clone)]
pub struct AppPaths {
    /// Creator maps, owned by the map sync.
    pub photo: PathBuf,
    /// User-imported maps, flat.
    pub custom: PathBuf,
    /// Gallery thumbnails, mirroring `photo/` and `custom/`.
    pub thumbs: PathBuf,
    /// Generated images (lobby custom maps, overlay preview).
    pub cache: PathBuf,
    pub ocr_models: PathBuf,
    pub settings_file: PathBuf,
    pub hotkeys_file: PathBuf,
}

impl AppPaths {
    pub fn new(data: &Path) -> Self {
        Self {
            photo: data.join("photo"),
            custom: data.join("custom"),
            thumbs: data.join("thumbs"),
            cache: data.join("cache"),
            ocr_models: data.join("ocr-models"),
            settings_file: data.join("settings-app.json"),
            hotkeys_file: data.join("hotkeys.json"),
        }
    }

    pub fn image_root(&self, kind: ImageKind) -> &Path {
        match kind {
            ImageKind::Photo => &self.photo,
            ImageKind::Custom => &self.custom,
            ImageKind::Thumb => &self.thumbs,
            ImageKind::Cache => &self.cache,
        }
    }

    pub fn create_dirs(&self) -> io::Result<()> {
        for dir in [&self.photo, &self.custom, &self.thumbs, &self.cache, &self.ocr_models] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}
