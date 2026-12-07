//! The production engine: PP-OCRv5 on ONNX Runtime behind the detector's OCR port.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use dbd_detector::{DownloadProgress, OcrEngine, OcrError, OcrLine, RgbaFrame, Roi, TextRecognizer, crop_rect};

use crate::engine::Engine;
use crate::onnx::OnnxFactory;
use crate::raster::RgbImage;
use crate::result::OcrOutput;
use crate::store::ModelStore;

/// PaddleOCR text recognition. Thread-safe: frames are read one at a time,
/// sessions are cached per script group until [`OcrEngine::dispose`].
pub struct PaddleOcr {
    engine: Engine<OnnxFactory>,
}

impl fmt::Debug for PaddleOcr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaddleOcr")
            .field("store", self.store())
            .finish_non_exhaustive()
    }
}

impl PaddleOcr {
    /// An engine caching its models in `models_dir` (the app passes `<app_data>/ocr-models`).
    pub fn new(models_dir: impl Into<PathBuf>) -> Self {
        Self::with_store(ModelStore::new(models_dir))
    }

    pub fn with_store(store: ModelStore) -> Self {
        Self {
            engine: Engine::new(OnnxFactory::new(Arc::new(store))),
        }
    }

    pub fn store(&self) -> &ModelStore {
        self.engine.factory().store()
    }

    /// Like [`TextRecognizer::recognize`], with boxes and the line-joined text.
    pub fn recognize_detailed(&self, frame: &RgbaFrame, roi: Roi) -> Result<OcrOutput, OcrError> {
        let rect = crop_rect(frame.width(), frame.height(), roi);
        let image = RgbImage::new(rect.width as usize, rect.height as usize, frame.crop_rgb(rect));
        self.engine.recognize(&image)
    }
}

impl TextRecognizer for PaddleOcr {
    fn recognize(&self, frame: &RgbaFrame, roi: Roi) -> Result<Vec<OcrLine>, OcrError> {
        Ok(self
            .recognize_detailed(frame, roi)?
            .items
            .into_iter()
            .map(|item| OcrLine {
                text: item.text,
                confidence: item.confidence as f32,
            })
            .collect())
    }
}

impl OcrEngine for PaddleOcr {
    fn prepare(&self, language: &str, on_progress: &(dyn Fn(DownloadProgress) + Sync)) -> Result<(), OcrError> {
        self.engine.prepare(language, on_progress)
    }

    fn dispose(&self) {
        self.engine.dispose();
    }
}
