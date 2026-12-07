//! Ports the detector depends on. Adapters live in `dbd-capture` (frames) and
//! `dbd-ocr` (text recognition); tests provide scripted fakes.

use crate::frame::{RgbaFrame, Roi};

/// One recognised text line.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    /// Recognition confidence on the PaddleOCR scale, `0.0..=1.0`.
    pub confidence: f32,
}

/// Machine-readable OCR failure categories, surfaced to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OcrErrorCode {
    /// The ONNX Runtime native library could not be loaded
    /// (Windows: missing `VC++` 2015-2022 redistributable).
    OcrNativeLoadFailed,
    OcrModelDownloadFailed,
    /// The runtime rejected a model file; it has been deleted so it re-downloads.
    OcrModelCorrupt,
    OcrWorkerFailed,
    OcrError,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{code:?}: {message}")]
pub struct OcrError {
    pub code: OcrErrorCode,
    pub model_id: Option<String>,
    pub message: String,
}

/// Text recognition over a region of a frame (detection + recognition).
pub trait TextRecognizer: Send + Sync {
    /// Recognises the text lines inside `roi`, in the engine's reading order.
    fn recognize(&self, frame: &RgbaFrame, roi: Roi) -> Result<Vec<OcrLine>, OcrError>;
}

/// Progress of a model download.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub model_id: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

/// A text recognizer whose models are loaded on demand for a game language.
pub trait OcrEngine: TextRecognizer {
    /// Selects the OCR language (upstream tesseract-style code: `eng`, `deu`,
    /// `chi_tra`, … or `all`) and loads its models, downloading them first if
    /// needed. Blocking; `recognize` uses the last prepared language and loads
    /// lazily if `prepare` has not finished.
    fn prepare(&self, language: &str, on_progress: &(dyn Fn(DownloadProgress) + Sync)) -> Result<(), OcrError>;

    /// Releases the inference sessions. In-flight downloads are not awaited.
    fn dispose(&self);
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen capture failed: {0}")]
    Capture(String),
}

/// Source of game frames.
pub trait FrameSource: Send {
    /// Captures the game window. `Ok(None)` when the game is not running.
    fn capture(&mut self) -> Result<Option<RgbaFrame>, CaptureError>;
}
