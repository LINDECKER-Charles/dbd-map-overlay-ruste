use crate::ports::{CaptureError, OcrError, OcrErrorCode};

/// Failure of one blocking step of a detection loop. A loop logs it and keeps going.
#[derive(Debug, thiserror::Error)]
pub enum DetectorError {
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    Ocr(#[from] OcrError),
}

impl DetectorError {
    /// Code reported to the UI: the OCR code, or the generic one.
    pub fn code(&self) -> OcrErrorCode {
        match self {
            Self::Ocr(e) => e.code,
            Self::Capture(_) => OcrErrorCode::OcrError,
        }
    }

    /// Bare message (upstream `err.message`), without the code prefix of `Display`.
    pub fn message(&self) -> String {
        match self {
            Self::Ocr(e) => e.message.clone(),
            Self::Capture(e) => e.to_string(),
        }
    }
}
