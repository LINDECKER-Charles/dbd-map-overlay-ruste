//! PaddleOCR (PP-OCRv5 mobile) text recognition on ONNX Runtime, ported from
//! the `paddleocr@1.2.0` npm package as the Electron app configured it, plus
//! the model catalogue and the on-demand model store. See `docs/upstream/ocr.md`.
//!
//! [`PaddleOcr`] implements the detector's [`dbd_detector::OcrEngine`] port.

mod catalog;
mod detection;
mod engine;
mod geometry;
mod onnx;
mod paddle;
mod raster;
mod recognition;
mod result;
mod store;

pub use catalog::{
    AssetKind, DETECTION_MODEL, DictionaryFormat, FALLBACK_ORDER, MIRROR_ENV, ModelAsset, ModelSource, RecognitionKey,
    default_sources, is_supported_language, recognition_keys_for, sources_for_asset,
};
pub use engine::DISPOSED_MESSAGE;
pub use geometry::Point;
pub use paddle::PaddleOcr;
pub use result::{OcrItem, OcrOutput, TextBox};
pub use store::{LoadedModel, MODELS_DIR_ENV, ModelStore, models_dir_or_env};
