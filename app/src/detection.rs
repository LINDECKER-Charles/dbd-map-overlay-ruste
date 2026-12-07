//! Map detection: owns the detector and translates its events into the IPC
//! state. Detector events arrive on detection threads and are queued to the
//! app context ([`crate::ctx`]), which acts on them.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dbd_capture::{GameWindowCapture, TitleMatcher};
use dbd_core::Settings;
use dbd_core::ipc::{DetectionState, KeybindStatus, LastDetection, ModelStatus, NotFoundReason, OcrFailure};
use dbd_core::settings::OCR_LANGUAGE_ALL;
use dbd_detector::events::{REASON_DETECTION_OFF, REASON_NO_TITLE, REASON_NO_WINDOW};
use dbd_detector::{DetectorEvent, DetectorSettings, MapDetector, MapDetectorConfig, OcrErrorCode};
use dbd_ocr::PaddleOcr;
use tokio::sync::{mpsc, watch};

pub struct Detection {
    detector: MapDetector,
    tx: watch::Sender<DetectionState>,
    /// Serialises start/stop.
    lock: Mutex<()>,
}

impl std::fmt::Debug for Detection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Detection")
            .field("state", &*self.tx.borrow())
            .finish_non_exhaustive()
    }
}

impl Detection {
    /// `events` receives every detector event, in order.
    pub fn new(
        models_dir: PathBuf,
        photo_dir: PathBuf,
        settings: watch::Receiver<Settings>,
        events: mpsc::UnboundedSender<DetectorEvent>,
    ) -> Self {
        let initial = settings.borrow().clone();
        let provider = move || DetectorSettings::from(&*settings.borrow());
        let sink = move |event: DetectorEvent| {
            let _ = events.send(event);
        };
        let mut config = MapDetectorConfig::new(
            Arc::new(PaddleOcr::new(models_dir)),
            Box::new(GameWindowCapture::new(TitleMatcher::dead_by_daylight())),
            Arc::new(provider),
            Arc::new(sink),
        );
        config.photo_dir = Some(photo_dir);
        Self {
            detector: MapDetector::new(config),
            tx: watch::channel(DetectionState {
                enabled: initial.map_detection,
                running: false,
                mode: initial.detection_mode,
                language: initial.ocr_language,
                model: None,
                keybind: None,
                last: None,
            })
            .0,
            lock: Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> DetectionState {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<DetectionState> {
        self.tx.subscribe()
    }

    /// Whether `settings` allow starting: a concrete game language is required.
    pub fn can_start(settings: &Settings) -> bool {
        let language = settings.ocr_language.trim();
        !language.is_empty() && language != OCR_LANGUAGE_ALL
    }

    /// Starts (or restarts, after a mode change) detection.
    pub fn start(&self) {
        let _guard = lock(&self.lock);
        if let Err(e) = self.detector.start_automatic() {
            tracing::error!(error = %e, "detection: cannot start");
            self.tx.send_modify(|s| {
                s.model = Some(ModelStatus::Error {
                    code: OcrFailure::OcrError,
                    model_id: None,
                    detail: e.to_string(),
                });
            });
        }
        self.refresh_running();
    }

    pub fn stop(&self) {
        let _guard = lock(&self.lock);
        self.detector.stop_automatic();
        self.tx.send_modify(|s| s.keybind = None);
        self.refresh_running();
    }

    pub fn trigger_keybind(&self) {
        self.detector.trigger_keybind_detection();
    }

    pub fn reload_realms(&self) {
        self.detector.reload_realms();
    }

    /// A user, lobby or external pick takes the overlay from the detector.
    pub fn release_overlay(&self) {
        self.detector.release_overlay();
    }

    /// Mirrors the settings the UI shows next to the detection state.
    pub fn sync_settings(&self, settings: &Settings) {
        self.tx.send_if_modified(|s| {
            let changed = s.enabled != settings.map_detection
                || s.mode != settings.detection_mode
                || s.language != settings.ocr_language;
            s.enabled = settings.map_detection;
            s.mode = settings.detection_mode;
            s.language.clone_from(&settings.ocr_language);
            changed
        });
        self.refresh_running();
    }

    pub fn set_last(&self, last: LastDetection) {
        self.tx.send_modify(|s| s.last = Some(last));
    }

    pub fn on_model_status(&self, status: &dbd_detector::ModelStatus) {
        let status = model_status(status);
        self.tx.send_modify(|s| s.model = Some(status));
        self.refresh_running();
    }

    /// Applies a keybind status; returns it for notices.
    pub fn on_keybind_status(&self, status: &dbd_detector::KeybindStatus) -> KeybindStatus {
        let status = keybind_status(status);
        let published = status.clone();
        self.tx.send_modify(|s| s.keybind = Some(published));
        status
    }

    fn refresh_running(&self) {
        let running = self.detector.is_running();
        self.tx
            .send_if_modified(|s| std::mem::replace(&mut s.running, running) != running);
    }
}

fn model_status(status: &dbd_detector::ModelStatus) -> ModelStatus {
    match status {
        dbd_detector::ModelStatus::Downloading {
            model_id,
            received_bytes,
            total_bytes,
            ..
        } => ModelStatus::Downloading {
            model_id: model_id.clone(),
            received: *received_bytes,
            total: *total_bytes,
        },
        dbd_detector::ModelStatus::Ready { .. } => ModelStatus::Ready,
        dbd_detector::ModelStatus::Error { code, message } => ModelStatus::Error {
            code: match code {
                OcrErrorCode::OcrNativeLoadFailed => OcrFailure::OcrNativeLoadFailed,
                OcrErrorCode::OcrModelDownloadFailed => OcrFailure::OcrModelDownloadFailed,
                OcrErrorCode::OcrModelCorrupt => OcrFailure::OcrModelCorrupt,
                OcrErrorCode::OcrWorkerFailed => OcrFailure::OcrWorkerFailed,
                OcrErrorCode::OcrError => OcrFailure::OcrError,
            },
            model_id: None,
            detail: message.clone(),
        },
    }
}

fn keybind_status(status: &dbd_detector::KeybindStatus) -> KeybindStatus {
    match status {
        dbd_detector::KeybindStatus::Scanning => KeybindStatus::Scanning,
        dbd_detector::KeybindStatus::Matched { .. } => KeybindStatus::Matched,
        dbd_detector::KeybindStatus::NotFound { reason, .. } => KeybindStatus::NotFound {
            reason: not_found_reason(reason),
        },
    }
}

pub fn not_found_reason(reason: &str) -> NotFoundReason {
    match reason {
        REASON_NO_TITLE => NotFoundReason::NoMapTitle,
        REASON_NO_WINDOW => NotFoundReason::GameNotFound,
        REASON_DETECTION_OFF => NotFoundReason::AutoDetectOff,
        other => NotFoundReason::Other {
            detail: other.to_owned(),
        },
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_map_to_codes() {
        assert_eq!(not_found_reason(REASON_NO_TITLE), NotFoundReason::NoMapTitle);
        assert_eq!(not_found_reason(REASON_NO_WINDOW), NotFoundReason::GameNotFound);
        assert_eq!(not_found_reason(REASON_DETECTION_OFF), NotFoundReason::AutoDetectOff);
        assert!(matches!(not_found_reason("x"), NotFoundReason::Other { .. }));
    }

    #[test]
    fn all_is_not_a_game_language() {
        let mut s = Settings::default();
        assert!(!Detection::can_start(&s));
        s.ocr_language = "eng".into();
        assert!(Detection::can_start(&s));
    }
}
