//! The detection service (upstream `MapDetector`, `docs/upstream/detection.md` §11):
//! wires capture, OCR and settings into the automatic loop or the keybind
//! detector, each on its own thread, and reports [`DetectorEvent`]s.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dbd_core::game_names::GameNames;
use dbd_core::settings::{DetectionMode, OCR_LANGUAGE_ALL, Settings};

use crate::clock::{Clock, Lifecycle, LoopToken, SystemClock};
use crate::endgame::{EndgameDetector, EndgameReading};
use crate::error::DetectorError;
use crate::events::{DetectorEvent, KeybindStatus, ModelStatus, REASON_DETECTION_OFF};
use crate::frame::RgbaFrame;
use crate::keybind::{BurstDeps, KeybindDetector, KeybindTimings};
use crate::name_index::NameIndex;
use crate::ocr_matcher::{MapMatch, OcrMatcher, title_lines};
use crate::ports::{DownloadProgress, FrameSource, OcrEngine, OcrError, TextRecognizer};
use crate::realm_keys::{RealmKeys, map_name_folds};
use crate::rois::MAP_NAME_ROI;
use crate::state_machine::{DetectionStateMachine, MachineDeps, MachineHandle, MachineState, Timings};
use crate::text::js_trim;
use crate::{lobby_classifier, screen_state};

/// Model download progress is reported at most this often.
const PROGRESS_THROTTLE: Duration = Duration::from_millis(500);

/// The settings the detector reads. `detection_mode` is read when detection
/// starts; the rest on every tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorSettings {
    pub detection_mode: DetectionMode,
    pub detect_in_customs: bool,
    pub endgame_detection: bool,
    /// Game language as an OCR code (`eng`, `deu`, `chi_tra`, …) or `all`.
    pub ocr_language: String,
}

impl DetectorSettings {
    /// The language to prepare: `all` when unset (upstream `(v || 'all').trim()`).
    pub fn language(&self) -> &str {
        if self.ocr_language.is_empty() {
            OCR_LANGUAGE_ALL
        } else {
            js_trim(&self.ocr_language)
        }
    }
}

impl Default for DetectorSettings {
    fn default() -> Self {
        Self::from(&Settings::default())
    }
}

impl From<&Settings> for DetectorSettings {
    fn from(s: &Settings) -> Self {
        Self {
            detection_mode: s.detection_mode,
            detect_in_customs: s.detect_in_customs,
            endgame_detection: s.endgame_detection,
            ocr_language: s.ocr_language.clone(),
        }
    }
}

/// Current settings, read again on every tick.
pub trait SettingsProvider: Send + Sync {
    fn detector_settings(&self) -> DetectorSettings;
}

impl<F: Fn() -> DetectorSettings + Send + Sync> SettingsProvider for F {
    fn detector_settings(&self) -> DetectorSettings {
        self()
    }
}

/// Receives the detector's events, from detection threads. Must not call
/// [`MapDetector::start_automatic`] or [`MapDetector::stop_automatic`]
/// synchronously: stopping waits for an emission in progress.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: DetectorEvent);
}

impl<F: Fn(DetectorEvent) + Send + Sync> EventSink for F {
    fn emit(&self, event: DetectorEvent) {
        self(event);
    }
}

/// Everything [`MapDetector`] depends on. Defaults: bundled game names, no
/// photo dir, system clock, production timings.
pub struct MapDetectorConfig {
    pub engine: Arc<dyn OcrEngine>,
    pub frames: Box<dyn FrameSource>,
    pub settings: Arc<dyn SettingsProvider>,
    pub sink: Arc<dyn EventSink>,
    pub game_names: GameNames,
    /// `<userData>/photo`: `<creator>/<realm>/` folders extend the realm list.
    pub photo_dir: Option<PathBuf>,
    pub clock: Arc<dyn Clock>,
    pub timings: Timings,
    pub keybind_timings: KeybindTimings,
}

impl MapDetectorConfig {
    pub fn new(
        engine: Arc<dyn OcrEngine>,
        frames: Box<dyn FrameSource>,
        settings: Arc<dyn SettingsProvider>,
        sink: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            engine,
            frames,
            settings,
            sink,
            game_names: GameNames::bundled(),
            photo_dir: None,
            clock: Arc::new(SystemClock::new()),
            timings: Timings::PRODUCTION,
            keybind_timings: KeybindTimings::PRODUCTION,
        }
    }
}

impl std::fmt::Debug for MapDetectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapDetectorConfig")
            .field("photo_dir", &self.photo_dir)
            .field("timings", &self.timings)
            .field("keybind_timings", &self.keybind_timings)
            .finish_non_exhaustive()
    }
}

/// Automatic map detection. Dropping it stops detection.
pub struct MapDetector {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for MapDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapDetector")
            .field("running", &self.is_running())
            .field("state", &self.machine_state())
            .finish_non_exhaustive()
    }
}

impl MapDetector {
    /// Indexes the game names and loads the realms; detection stays off.
    pub fn new(config: MapDetectorConfig) -> Self {
        let index = NameIndex::build(&config.game_names);
        let folds = map_name_folds(index.english_keys.iter().map(String::as_str));
        let realms = RealmKeys::new(Vec::<String>::new());
        realms.reload(config.photo_dir.as_deref(), &folds);
        let inner = Inner {
            matcher: OcrMatcher::from_index(&index, realms.clone()),
            endgame: EndgameDetector::new(&index.continue_keywords),
            realms,
            map_name_folds: folds,
            photo_dir: config.photo_dir,
            engine: config.engine,
            frames: Mutex::new(config.frames),
            settings: config.settings,
            sink: config.sink,
            clock: config.clock,
            timings: config.timings,
            keybind_timings: config.keybind_timings,
            model: Mutex::default(),
            language: Mutex::default(),
            session: Mutex::default(),
        };
        Self { inner: Arc::new(inner) }
    }

    /// Starts detection in the configured mode and prepares the OCR models in
    /// parallel (a first run downloads them). Calling it again while running
    /// only prepares again, which reports `ready` once more.
    pub fn start_automatic(&self) -> std::io::Result<()> {
        let settings = self.inner.settings.detector_settings();
        let language = settings.language().to_owned();
        *lock(&self.inner.language) = Some(language.clone());
        let token = {
            let mut session = lock(&self.inner.session);
            if session.is_none() {
                *session = Some(Inner::start_session(&self.inner, settings.detection_mode)?);
            }
            session.as_ref().and_then(|s| s.lifecycle.token())
        };
        if let Some(token) = token {
            Inner::spawn_prepare(&self.inner, language, token)?;
        }
        Ok(())
    }

    /// Stops detection and releases the OCR sessions, without waiting for a
    /// read or a download in flight; nothing is reported by them afterwards.
    pub fn stop_automatic(&self) {
        let session = lock(&self.inner.session).take();
        if let Some(session) = session {
            session.stop();
        }
        self.inner.engine.dispose();
    }

    /// Detect-map hotkey: one burst of reads, in keybind mode only. With
    /// detection off, tells the user to turn it on.
    pub fn trigger_keybind_detection(&self) {
        let session = lock(&self.inner.session);
        match session.as_ref().map(|s| &s.mode) {
            None => {
                drop(session);
                tracing::info!("detect-map key pressed, ignored (detection is off)");
                self.inner.emit(DetectorEvent::KeybindStatus(KeybindStatus::NotFound {
                    reason: REASON_DETECTION_OFF.to_owned(),
                    reads: None,
                }));
            }
            Some(Mode::Automatic(_)) => tracing::info!("detect-map key pressed, ignored (automatic mode)"),
            Some(Mode::Keybind(detector)) => {
                let Some(burst) = detector.trigger() else { return };
                let mut deps = LiveDeps {
                    inner: Arc::clone(&self.inner),
                    token: burst.token().clone(),
                };
                let spawned = std::thread::Builder::new()
                    .name("dbd-detector-burst".into())
                    .spawn(move || burst.run(&mut deps));
                if let Err(e) = spawned {
                    tracing::error!("cannot start the detection burst: {e}");
                }
            }
        }
    }

    /// Re-scans the photo dir for realm folders (after a catalogue sync). Cumulative.
    pub fn reload_realms(&self) {
        self.inner
            .realms
            .reload(self.inner.photo_dir.as_deref(), &self.inner.map_name_folds);
    }

    /// The user set or hid a map by hand: the end of the current match must
    /// not clear it. Detection keeps running (upstream `MapDetector.stop()`).
    pub fn release_overlay(&self) {
        if let Some(Session {
            mode: Mode::Automatic(handle),
            ..
        }) = lock(&self.inner.session).as_ref()
        {
            handle.release_overlay();
        }
    }

    /// Whether detection is on, in either mode.
    pub fn is_running(&self) -> bool {
        lock(&self.inner.session).is_some()
    }

    /// State of the automatic loop, for diagnostics.
    pub fn machine_state(&self) -> Option<MachineState> {
        match &lock(&self.inner.session).as_ref()?.mode {
            Mode::Automatic(handle) => Some(handle.state()),
            Mode::Keybind(_) => None,
        }
    }
}

impl Drop for MapDetector {
    fn drop(&mut self) {
        if self.is_running() {
            self.stop_automatic();
        }
    }
}

/// One start..stop span of detection.
struct Session {
    lifecycle: Lifecycle,
    mode: Mode,
}

enum Mode {
    Automatic(MachineHandle),
    Keybind(KeybindDetector),
}

impl Session {
    fn stop(self) {
        match self.mode {
            Mode::Keybind(detector) => detector.stop(),
            Mode::Automatic(_) => self.lifecycle.stop(),
        }
    }
}

#[derive(Debug, Default)]
struct ModelTracker {
    /// The last status sent was an error: the next successful OCR sends `ready`.
    last_was_error: bool,
    last_progress_at: Option<Duration>,
}

struct Inner {
    engine: Arc<dyn OcrEngine>,
    /// Shared by the loop and burst threads; never held across OCR.
    frames: Mutex<Box<dyn FrameSource>>,
    settings: Arc<dyn SettingsProvider>,
    sink: Arc<dyn EventSink>,
    clock: Arc<dyn Clock>,
    timings: Timings,
    keybind_timings: KeybindTimings,
    matcher: OcrMatcher,
    endgame: EndgameDetector,
    realms: RealmKeys,
    map_name_folds: HashSet<String>,
    photo_dir: Option<PathBuf>,
    model: Mutex<ModelTracker>,
    /// Language last handed to `OcrEngine::prepare`.
    language: Mutex<Option<String>>,
    session: Mutex<Option<Session>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    fn start_session(this: &Arc<Self>, mode: DetectionMode) -> std::io::Result<Session> {
        let lifecycle = Lifecycle::new();
        let mode = match mode {
            DetectionMode::Keybind => {
                let detector = KeybindDetector::new(lifecycle.clone(), Arc::clone(&this.clock), this.keybind_timings);
                detector.start();
                Mode::Keybind(detector)
            }
            DetectionMode::Automatic => {
                let token = lifecycle.start().expect("a new lifecycle is stopped");
                let deps = LiveDeps {
                    inner: Arc::clone(this),
                    token: token.clone(),
                };
                let mut machine = DetectionStateMachine::new(deps, this.timings);
                let handle = machine.handle();
                let clock = Arc::clone(&this.clock);
                std::thread::Builder::new().name("dbd-detector".into()).spawn(move || {
                    if catch_unwind(AssertUnwindSafe(|| machine.run(&token, &*clock))).is_err() {
                        tracing::error!("detection loop crashed");
                    }
                })?;
                Mode::Automatic(handle)
            }
        };
        Ok(Session { lifecycle, mode })
    }

    /// Warms the models up next to the loop; `ready`/`error` only while `token` is live.
    fn spawn_prepare(this: &Arc<Self>, language: String, token: LoopToken) -> std::io::Result<()> {
        let inner = Arc::clone(this);
        std::thread::Builder::new()
            .name("dbd-ocr-prepare".into())
            .spawn(move || {
                let result = inner.engine.prepare(&language, &|p| inner.on_download_progress(&p));
                token.run_if_live(|| match result {
                    Ok(()) => inner.send_model_status(ModelStatus::ready()),
                    Err(e) => {
                        tracing::error!("OCR model preparation failed: {}", e.message);
                        inner.send_model_status(ModelStatus::error(&e));
                    }
                });
            })?;
        Ok(())
    }

    fn emit(&self, event: DetectorEvent) {
        self.sink.emit(event);
    }

    fn send_model_status(&self, status: ModelStatus) {
        let mut model = lock(&self.model);
        model.last_was_error = status.is_error();
        self.emit(DetectorEvent::ModelStatus(status));
    }

    fn send_model_error(&self, err: &DetectorError) {
        self.send_model_status(ModelStatus::error_with(err.code(), &err.message()));
    }

    fn on_download_progress(&self, p: &DownloadProgress) {
        let now = self.clock.now();
        let mut model = lock(&self.model);
        if model
            .last_progress_at
            .is_some_and(|at| now.saturating_sub(at) < PROGRESS_THROTTLE)
        {
            return;
        }
        // Logged at the event rate: per chunk, it buried the debug log.
        tracing::info!(
            "downloading OCR model {}: {}/{} MB",
            p.model_id,
            p.received_bytes / 1_000_000,
            p.total_bytes / 1_000_000
        );
        model.last_progress_at = Some(now);
        model.last_was_error = false;
        self.emit(DetectorEvent::ModelStatus(ModelStatus::downloading(p)));
    }

    /// An OCR call succeeded: clears an error shown earlier.
    fn note_ocr_working(&self) {
        let mut model = lock(&self.model);
        if model.last_was_error {
            model.last_was_error = false;
            self.emit(DetectorEvent::ModelStatus(ModelStatus::ready()));
        }
    }

    /// Upstream reads the language on every OCR call: a change made while
    /// detection runs loads the new models before the next read.
    fn sync_language(&self) -> Result<(), OcrError> {
        let language = self.settings.detector_settings().language().to_owned();
        {
            let mut current = lock(&self.language);
            if current.as_deref() == Some(language.as_str()) {
                return Ok(());
            }
            *current = Some(language.clone());
        }
        self.engine.prepare(&language, &|p| self.on_download_progress(&p))
    }

    fn capture(&self) -> Result<Option<RgbaFrame>, DetectorError> {
        Ok(lock(&self.frames).capture()?)
    }
}

/// The production dependencies of one loop or burst.
struct LiveDeps {
    inner: Arc<Inner>,
    token: LoopToken,
}

impl LiveDeps {
    fn ocr<T>(&self, read: impl FnOnce(&dyn TextRecognizer) -> Result<T, OcrError>) -> Result<T, DetectorError> {
        self.inner.sync_language()?;
        let engine: &dyn TextRecognizer = &*self.inner.engine;
        let out = read(engine)?;
        self.token.run_if_live(|| self.inner.note_ocr_working());
        Ok(out)
    }

    fn read_map_title(&self, frame: &RgbaFrame) -> Result<Option<MapMatch>, DetectorError> {
        let started = self.inner.clock.now();
        let lines = self.ocr(|ocr| ocr.recognize(frame, MAP_NAME_ROI))?;
        let titles = title_lines(&lines);
        tracing::debug!(
            "OCR in {:?}, lines: {}",
            self.inner.clock.now().saturating_sub(started),
            if titles.is_empty() {
                "<none>".to_owned()
            } else {
                titles.join(" | ")
            }
        );
        if titles.is_empty() {
            return Ok(None);
        }
        Ok(self.inner.matcher.match_lines(&titles))
    }

    fn report_map(&self, key: &str) {
        self.token.run_if_live(|| {
            tracing::info!("matched -> {key}");
            self.inner.emit(DetectorEvent::MapDetected(show_map_key(key)));
        });
    }
}

/// Upstream sends `key.replace(/'/g, '').trim()`: only the ASCII apostrophe
/// goes; the catalogue folds the rest when it resolves the key.
fn show_map_key(key: &str) -> String {
    js_trim(&key.replace('\'', "")).to_owned()
}

impl MachineDeps for LiveDeps {
    type Frame = RgbaFrame;

    fn capture_frame(&mut self) -> Result<Option<RgbaFrame>, DetectorError> {
        self.inner.capture()
    }

    fn has_filled_progress_bar(&mut self, frame: &RgbaFrame) -> Result<bool, DetectorError> {
        Ok(screen_state::has_filled_progress_bar(frame))
    }

    fn is_custom_lobby(&mut self, frame: &RgbaFrame) -> Result<bool, DetectorError> {
        self.ocr(|ocr| lobby_classifier::is_custom_lobby(ocr, frame))
    }

    fn recognize_map_text(&mut self, frame: &RgbaFrame) -> Result<Option<MapMatch>, DetectorError> {
        self.read_map_title(frame)
    }

    fn detect_endgame(&mut self, frame: &RgbaFrame) -> Result<EndgameReading, DetectorError> {
        self.ocr(|ocr| self.inner.endgame.detect(ocr, frame))
    }

    fn on_map_detected(&mut self, key: &str) {
        self.report_map(key);
    }

    fn on_match_ended(&mut self, reason: &str) {
        self.token.run_if_live(|| {
            tracing::info!("match ended ({reason}), clearing overlay");
            self.inner.emit(DetectorEvent::MatchEnded(reason.to_owned()));
        });
    }

    fn detect_in_customs(&mut self) -> bool {
        self.inner.settings.detector_settings().detect_in_customs
    }

    fn endgame_enabled(&mut self) -> bool {
        self.inner.settings.detector_settings().endgame_detection
    }
}

impl BurstDeps for LiveDeps {
    type Frame = RgbaFrame;

    fn capture_frame(&mut self) -> Result<Option<RgbaFrame>, DetectorError> {
        self.inner.capture()
    }

    fn recognize_map_text(&mut self, frame: &RgbaFrame) -> Result<Option<MapMatch>, DetectorError> {
        self.read_map_title(frame)
    }

    fn on_map_detected(&mut self, key: &str) {
        self.report_map(key);
    }

    fn on_status(&mut self, status: KeybindStatus) {
        self.token
            .run_if_live(|| self.inner.emit(DetectorEvent::KeybindStatus(status)));
    }

    fn on_error(&mut self, error: &DetectorError) {
        self.token.run_if_live(|| self.inner.send_model_error(error));
    }
}

#[cfg(test)]
mod tests;
