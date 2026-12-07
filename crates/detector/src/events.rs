//! Events the detector reports to the UI, with the upstream channel names and
//! JSON payloads (`docs/upstream/detection.md` §1.2).

use serde::{Deserialize, Serialize};

use crate::frame::js_round;
use crate::ports::{DownloadProgress, OcrError, OcrErrorCode};

pub const READY_MESSAGE: &str = "OCR models ready.";
pub const REASON_NO_TITLE: &str = "no map title seen";
pub const REASON_NO_WINDOW: &str = "Dead by Daylight window not found";
pub const REASON_DETECTION_OFF: &str = "Auto-detect is off, turn on the switch in the top bar";

/// One detector event. Serialises as its payload alone; route it with [`DetectorEvent::channel`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum DetectorEvent {
    /// `show-map-command`: `Realm/Map` or `Map`, ASCII apostrophes removed.
    MapDetected(String),
    /// `map-detector-clear`: why the match is considered over.
    MatchEnded(String),
    ModelStatus(ModelStatus),
    KeybindStatus(KeybindStatus),
}

impl DetectorEvent {
    /// Upstream IPC channel name.
    pub const fn channel(&self) -> &'static str {
        match self {
            Self::MapDetected(_) => "show-map-command",
            Self::MatchEnded(_) => "map-detector-clear",
            Self::ModelStatus(_) => "map-detector-model-status",
            Self::KeybindStatus(_) => "map-detector-keybind-status",
        }
    }
}

/// State of the OCR models, for the settings UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ModelStatus {
    Downloading {
        model_id: String,
        received_bytes: u64,
        total_bytes: u64,
        message: String,
    },
    Ready {
        message: String,
    },
    Error {
        code: OcrErrorCode,
        message: String,
    },
}

impl ModelStatus {
    pub fn ready() -> Self {
        Self::Ready {
            message: READY_MESSAGE.to_owned(),
        }
    }

    pub fn downloading(p: &DownloadProgress) -> Self {
        let percent = js_round(p.received_bytes as f64 / p.total_bytes.max(1) as f64 * 100.0);
        Self::Downloading {
            model_id: p.model_id.clone(),
            received_bytes: p.received_bytes,
            total_bytes: p.total_bytes,
            message: format!("Downloading the {} OCR model… {percent}%", p.model_id),
        }
    }

    /// User-facing explanation of an OCR failure, per error code.
    pub fn error(err: &OcrError) -> Self {
        Self::error_with(err.code, &err.message)
    }

    /// Same, for a failure not raised by the OCR engine (reported as [`OcrErrorCode::OcrError`]).
    pub fn error_with(code: OcrErrorCode, detail: &str) -> Self {
        let message = match code {
            OcrErrorCode::OcrNativeLoadFailed => format!(
                "The OCR engine could not start on this system ({detail}). On Windows, install the latest Microsoft Visual C++ Redistributable (x64) and restart the app."
            ),
            OcrErrorCode::OcrModelDownloadFailed => format!(
                "Could not download the OCR model for your game language ({detail}). Detection will stay off until the download succeeds — check your connection and toggle auto-detect again."
            ),
            OcrErrorCode::OcrWorkerFailed => {
                format!("The OCR engine stopped unexpectedly ({detail}). Toggle auto-detect to restart it.")
            }
            OcrErrorCode::OcrModelCorrupt => format!(
                "The OCR model on disk was damaged and has been removed ({detail}). It will be downloaded again — toggle auto-detect to retry."
            ),
            OcrErrorCode::OcrError => format!("The OCR engine failed ({detail})."),
        };
        Self::Error { code, message }
    }

    pub(crate) fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }
}

/// Progress of a keybind-triggered burst of reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum KeybindStatus {
    Scanning,
    Matched {
        key: String,
        reads: u32,
    },
    NotFound {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reads: Option<u32>,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn to_json(e: &DetectorEvent) -> serde_json::Value {
        serde_json::to_value(e).unwrap()
    }

    #[test]
    fn payloads_match_upstream_ipc() {
        let map = DetectorEvent::MapDetected("Autohaven Wreckers/Wreckers Yard".into());
        assert_eq!(map.channel(), "show-map-command");
        assert_eq!(to_json(&map), json!("Autohaven Wreckers/Wreckers Yard"));

        let end = DetectorEvent::MatchEnded("end screen confident read: \"CONTINUE\" (0.99)".into());
        assert_eq!(end.channel(), "map-detector-clear");
        assert_eq!(to_json(&end), json!("end screen confident read: \"CONTINUE\" (0.99)"));

        let ready = DetectorEvent::ModelStatus(ModelStatus::ready());
        assert_eq!(ready.channel(), "map-detector-model-status");
        assert_eq!(
            to_json(&ready),
            json!({"state": "ready", "message": "OCR models ready."})
        );

        let progress = DownloadProgress {
            model_id: "en_PP-OCRv4_rec".into(),
            received_bytes: 1_250_000,
            total_bytes: 10_000_000,
        };
        assert_eq!(
            to_json(&DetectorEvent::ModelStatus(ModelStatus::downloading(&progress))),
            json!({
                "state": "downloading",
                "modelId": "en_PP-OCRv4_rec",
                "receivedBytes": 1_250_000,
                "totalBytes": 10_000_000,
                "message": "Downloading the en_PP-OCRv4_rec OCR model… 13%",
            })
        );

        let err = OcrError {
            code: OcrErrorCode::OcrModelDownloadFailed,
            model_id: Some("det".into()),
            message: "HTTP 404".into(),
        };
        assert_eq!(
            to_json(&DetectorEvent::ModelStatus(ModelStatus::error(&err))),
            json!({
                "state": "error",
                "code": "OCR_MODEL_DOWNLOAD_FAILED",
                "message": "Could not download the OCR model for your game language (HTTP 404). Detection will stay off until the download succeeds — check your connection and toggle auto-detect again.",
            })
        );

        let scanning = DetectorEvent::KeybindStatus(KeybindStatus::Scanning);
        assert_eq!(scanning.channel(), "map-detector-keybind-status");
        assert_eq!(to_json(&scanning), json!({"state": "scanning"}));
        assert_eq!(
            to_json(&DetectorEvent::KeybindStatus(KeybindStatus::Matched {
                key: "The MacMillan Estate/Coal Tower".into(),
                reads: 2
            })),
            json!({"state": "matched", "key": "The MacMillan Estate/Coal Tower", "reads": 2})
        );
        assert_eq!(
            to_json(&DetectorEvent::KeybindStatus(KeybindStatus::NotFound {
                reason: REASON_DETECTION_OFF.into(),
                reads: None
            })),
            json!({"state": "not-found", "reason": "Auto-detect is off, turn on the switch in the top bar"})
        );
        assert_eq!(
            to_json(&DetectorEvent::KeybindStatus(KeybindStatus::NotFound {
                reason: REASON_NO_TITLE.into(),
                reads: Some(20)
            })),
            json!({"state": "not-found", "reason": "no map title seen", "reads": 20})
        );
    }

    #[test]
    fn error_messages_are_verbatim_per_code() {
        let msg = |code| match ModelStatus::error_with(code, "boom") {
            ModelStatus::Error { message, .. } => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            msg(OcrErrorCode::OcrNativeLoadFailed),
            "The OCR engine could not start on this system (boom). On Windows, install the latest Microsoft Visual C++ Redistributable (x64) and restart the app."
        );
        assert_eq!(
            msg(OcrErrorCode::OcrWorkerFailed),
            "The OCR engine stopped unexpectedly (boom). Toggle auto-detect to restart it."
        );
        assert_eq!(
            msg(OcrErrorCode::OcrModelCorrupt),
            "The OCR model on disk was damaged and has been removed (boom). It will be downloaded again — toggle auto-detect to retry."
        );
        assert_eq!(msg(OcrErrorCode::OcrError), "The OCR engine failed (boom).");
    }

    #[test]
    fn download_percent_survives_an_unknown_total() {
        let p = DownloadProgress {
            model_id: "det".into(),
            received_bytes: 0,
            total_bytes: 0,
        };
        let ModelStatus::Downloading { message, .. } = ModelStatus::downloading(&p) else {
            unreachable!()
        };
        assert_eq!(message, "Downloading the det OCR model… 0%");
    }
}
