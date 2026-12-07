//! On-disk model cache and downloader (`src/core/ocr/model-store.js`).
//!
//! Layout: `<root>/<model-id>/inference.onnx`, plus `dict.txt` for recognition
//! models — the layout of the Electron app and of a self-hosted mirror, so an
//! existing `ocr-models` directory is reused as is.

mod dictionary;
mod http;
mod tar;

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dbd_detector::{DownloadProgress, OcrError, OcrErrorCode};

use crate::catalog::{AssetKind, DictionaryFormat, ModelAsset, ModelSource, default_sources};
use dictionary::{format_text_dictionary, parse_text_dictionary, read_yaml_dictionary};
use http::{FetchError, HttpClient};
use tar::{extract_tar_entries, pick_entry};

const MODEL_FILE: &str = "inference.onnx";
const DICTIONARY_FILE: &str = "dict.txt";
const RETRY_BACKOFF: Duration = Duration::from_millis(1500);
const MIN_SIZE_RATIO: f64 = 0.9;

/// Environment variable overriding the models directory (developer runs, tests).
pub const MODELS_DIR_ENV: &str = "OCR_MODELS_DIR";

/// `$OCR_MODELS_DIR` when set and non-empty, else `fallback` (the app passes
/// `<app_data>/ocr-models`).
pub fn models_dir_or_env(fallback: impl Into<PathBuf>) -> PathBuf {
    resolve_models_dir(std::env::var_os(MODELS_DIR_ENV), fallback)
}

fn resolve_models_dir(env_value: Option<std::ffi::OsString>, fallback: impl Into<PathBuf>) -> PathBuf {
    env_value
        .filter(|v| !v.is_empty())
        .map_or_else(|| fallback.into(), PathBuf::from)
}

/// A model available on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedModel {
    pub model_path: PathBuf,
    /// CTC classes after the blank, space class last; `None` for detection.
    pub dictionary: Option<Vec<String>>,
}

type SourcesFn = dyn Fn(&ModelAsset) -> Vec<ModelSource> + Send + Sync;

/// Downloads models on demand and serves them from the cache afterwards.
pub struct ModelStore {
    root: PathBuf,
    sources: Box<SourcesFn>,
    http: HttpClient,
    retry_backoff: Duration,
    /// One in-flight `ensure` per model id, so concurrent callers never write the same files.
    in_flight: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl fmt::Debug for ModelStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// What one source produced, before validation.
struct Fetched {
    onnx: Vec<u8>,
    dictionary: Option<Vec<String>>,
}

impl ModelStore {
    /// A store under `root` using the catalogue's sources (mirror from
    /// `OCR_MODEL_MIRROR`, then HuggingFace, then the official archive).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_sources(root, default_sources)
    }

    /// A store with its own source list (tests, self-hosting).
    pub fn with_sources(
        root: impl Into<PathBuf>,
        sources: impl Fn(&ModelAsset) -> Vec<ModelSource> + Send + Sync + 'static,
    ) -> Self {
        Self {
            root: root.into(),
            sources: Box::new(sources),
            http: HttpClient::default(),
            retry_backoff: RETRY_BACKOFF,
            in_flight: Mutex::default(),
        }
    }

    /// Overrides the pause between two attempts on the same source (`backoff × attempt`).
    #[must_use]
    pub fn with_retry_backoff(mut self, backoff: Duration) -> Self {
        self.retry_backoff = backoff;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir_for(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    /// Whether `asset` is on disk, complete (at least 90 % of the catalogue size)
    /// and, for recognition models, with its dictionary.
    pub fn has(&self, asset: &ModelAsset) -> bool {
        let dir = self.dir_for(&asset.id);
        let Ok(meta) = fs::metadata(dir.join(MODEL_FILE)) else {
            return false;
        };
        meta.len() >= minimum_model_bytes(asset)
            && (asset.kind != AssetKind::Recognition || dir.join(DICTIONARY_FILE).is_file())
    }

    /// The cached model, or `None` when [`Self::has`] is false or it cannot be read.
    pub fn load(&self, asset: &ModelAsset) -> Option<LoadedModel> {
        if !self.has(asset) {
            return None;
        }
        let dir = self.dir_for(&asset.id);
        let dictionary_path = dir.join(DICTIONARY_FILE);
        let dictionary = if dictionary_path.is_file() {
            Some(parse_text_dictionary(&fs::read_to_string(dictionary_path).ok()?))
        } else {
            None
        };
        Some(LoadedModel {
            model_path: dir.join(MODEL_FILE),
            dictionary,
        })
    }

    /// Deletes a model directory; a missing one is not an error.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        match fs::remove_dir_all(self.dir_for(id)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Returns the cached model, downloading it first when missing. Each source
    /// is tried up to its attempt budget; 401/403/404 skip to the next source.
    pub fn ensure(
        &self,
        asset: &ModelAsset,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<LoadedModel, OcrError> {
        let lock = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(in_flight.entry(asset.id.to_string()).or_default())
        };
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = self.load(asset) {
            return Ok(cached);
        }

        let mut failures = Vec::new();
        for source in (self.sources)(asset) {
            let attempts = source.attempts().max(1);
            for attempt in 1..=attempts {
                tracing::info!(model = %asset.id, source = source.label(), attempt, attempts, "ModelStore: fetching");
                let started = Instant::now();
                let outcome = self
                    .fetch(asset, &source, on_progress)
                    .and_then(|fetched| {
                        self.write(asset, &fetched)
                            .map_err(|e| SourceError::Other(e.to_string()))
                    })
                    .and_then(|()| {
                        self.load(asset)
                            .ok_or_else(|| SourceError::Other("model written but not readable back".into()))
                    });
                match outcome {
                    Ok(model) => {
                        tracing::info!(
                            model = %asset.id,
                            source = source.label(),
                            ms = started.elapsed().as_millis() as u64,
                            dictionary_entries = model.dictionary.as_ref().map_or(0, Vec::len),
                            "ModelStore: ready"
                        );
                        return Ok(model);
                    }
                    Err(error) => {
                        tracing::warn!(model = %asset.id, source = source.label(), %error, "ModelStore: attempt failed");
                        failures.push(format!("{}: {error}", source.label()));
                        if error.is_permanent() {
                            break;
                        }
                        if attempt < attempts {
                            std::thread::sleep(self.retry_backoff * attempt);
                        }
                    }
                }
            }
        }
        Err(OcrError {
            code: OcrErrorCode::OcrModelDownloadFailed,
            model_id: Some(asset.id.to_string()),
            message: format!(
                "Could not download OCR model {}. Tried {} attempt(s): {}",
                asset.id,
                failures.len(),
                failures.join(" | ")
            ),
        })
    }

    fn fetch(
        &self,
        asset: &ModelAsset,
        source: &ModelSource,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<Fetched, SourceError> {
        let mut report = |received: u64, total: Option<u64>| {
            on_progress(DownloadProgress {
                model_id: asset.id.to_string(),
                received_bytes: received,
                total_bytes: total.filter(|&t| t > 0).unwrap_or(asset.bytes),
            });
        };
        let fetched = match source {
            ModelSource::Files {
                base,
                dictionary,
                format,
                ..
            } => {
                let onnx = self.http.get(&format!("{base}/{MODEL_FILE}"), &mut report)?;
                let dictionary = match self.http.get(&format!("{base}/{dictionary}"), &mut |_, _| {}) {
                    Ok(raw) => match format {
                        DictionaryFormat::Yaml => read_yaml_dictionary(&raw).map_err(SourceError::Other)?,
                        DictionaryFormat::Text => Some(parse_text_dictionary(&String::from_utf8_lossy(&raw))),
                    },
                    Err(e) if e.is_permanent() => None,
                    Err(e) => return Err(e.into()),
                };
                Fetched { onnx, dictionary }
            }
            ModelSource::Tar { url, .. } => {
                let archive = self.http.get(url, &mut report)?;
                let entries = extract_tar_entries(&archive);
                let onnx = pick_entry(&entries, MODEL_FILE).map_err(SourceError::Other)?.to_vec();
                let yml = pick_entry(&entries, "inference.yml").map_err(SourceError::Other)?;
                Fetched {
                    onnx,
                    dictionary: read_yaml_dictionary(yml).map_err(SourceError::Other)?,
                }
            }
        };
        let minimum = minimum_model_bytes(asset);
        if (fetched.onnx.len() as u64) < minimum {
            return Err(SourceError::Other(format!(
                "truncated model: got {} bytes, expected at least {minimum}",
                fetched.onnx.len()
            )));
        }
        if asset.kind == AssetKind::Recognition && fetched.dictionary.as_ref().is_none_or(Vec::is_empty) {
            return Err(SourceError::Other(
                "recognition model came without its dictionary".into(),
            ));
        }
        Ok(fetched)
    }

    /// Writes the dictionary first and renames the model into place last, so
    /// an interruption leaves either nothing usable or a complete model.
    fn write(&self, asset: &ModelAsset, fetched: &Fetched) -> io::Result<()> {
        let dir = self.dir_for(&asset.id);
        fs::create_dir_all(&dir)?;
        let model = dir.join(MODEL_FILE);
        match fs::remove_file(&model) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if let Some(dictionary) = &fetched.dictionary {
            fs::write(dir.join(DICTIONARY_FILE), format_text_dictionary(dictionary))?;
        }
        let tmp = dir.join(format!("{MODEL_FILE}.tmp"));
        fs::write(&tmp, &fetched.onnx)?;
        fs::rename(&tmp, &model)
    }
}

fn minimum_model_bytes(asset: &ModelAsset) -> u64 {
    (asset.bytes as f64 * MIN_SIZE_RATIO).floor() as u64
}

#[derive(Debug, thiserror::Error)]
enum SourceError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("{0}")]
    Other(String),
}

impl SourceError {
    fn is_permanent(&self) -> bool {
        matches!(self, Self::Fetch(e) if e.is_permanent())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_dir_env_override_wins_when_set() {
        assert_eq!(
            resolve_models_dir(Some("/tmp/some-models".into()), "/app"),
            PathBuf::from("/tmp/some-models")
        );
        assert_eq!(resolve_models_dir(None, "/app"), PathBuf::from("/app"));
        assert_eq!(resolve_models_dir(Some("".into()), "/app"), PathBuf::from("/app"));
    }

    #[test]
    fn the_size_floor_is_ninety_percent_of_the_archive() {
        assert_eq!(minimum_model_bytes(&crate::catalog::DETECTION_MODEL), 4_359_168);
        assert_eq!(
            minimum_model_bytes(&crate::catalog::RecognitionKey::Default.model()),
            15_031_296
        );
    }
}
