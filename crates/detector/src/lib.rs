//! Automatic map detection, ported from upstream `src/core/map-detector*`.
//!
//! See `docs/upstream/detection.md` for the reference behaviour. Frames and
//! OCR come through [`ports`]; [`MapDetector`] runs the loops on dedicated
//! threads and reports [`DetectorEvent`]s.

pub mod clock;
pub mod detector;
pub mod endgame;
pub mod error;
pub mod events;
pub mod frame;
pub mod keybind;
pub mod lobby_classifier;
pub mod name_index;
pub mod ocr_matcher;
pub mod ports;
pub mod realm_keys;
pub mod rois;
pub mod screen_state;
pub mod state_machine;
mod text;

#[cfg(test)]
mod test_support;

pub use clock::{Clock, Lifecycle, LoopToken, SystemClock};
pub use detector::{DetectorSettings, EventSink, MapDetector, MapDetectorConfig, SettingsProvider};
pub use endgame::{EndgameDetector, EndgameReading};
pub use error::DetectorError;
pub use events::{DetectorEvent, KeybindStatus, ModelStatus};
pub use frame::{PixelRect, RgbaFrame, Roi, crop_rect};
pub use keybind::{KeybindDetector, KeybindTimings};
pub use name_index::NameIndex;
pub use ocr_matcher::{MapMatch, OcrMatcher};
pub use ports::{
    CaptureError, DownloadProgress, FrameSource, OcrEngine, OcrError, OcrErrorCode, OcrLine, TextRecognizer,
};
pub use realm_keys::RealmKeys;
pub use rois::{ENDGAME_ROI, LOBBY_ROI, MAP_NAME_ROI};
pub use screen_state::has_filled_progress_bar;
pub use state_machine::{MachineState, Timings};
