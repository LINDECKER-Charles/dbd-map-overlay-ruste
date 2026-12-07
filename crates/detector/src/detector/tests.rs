//! Orchestrator tests on real threads, synchronised by channels and gates
//! (the loop logic itself is covered on virtual time in `state_machine`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::ThreadId;
use std::time::Instant;

use super::*;
use crate::events::{READY_MESSAGE, REASON_NO_TITLE};
use crate::frame::Roi;
use crate::ports::{CaptureError, OcrErrorCode, OcrLine};
use crate::rois::ENDGAME_ROI;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Screen {
    Lobby = 1,
    Loading = 2,
    Intro = 3,
    End = 4,
}

/// 640×360 frame tagged with `screen` in its top-left pixel; `Loading` has a
/// real loading bar the production pixel heuristic detects.
fn frame(screen: Screen) -> RgbaFrame {
    let (w, h) = (640_usize, 360_usize);
    let mut data = vec![0_u8; w * h * 4];
    for px in data.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    data[0] = screen as u8;
    if screen == Screen::Loading {
        for y in 324..330 {
            for x in 230..410 {
                data[(y * w + x) * 4..][..3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
    RgbaFrame::new(640, 360, data).unwrap()
}

fn screen_of(frame: &RgbaFrame) -> Screen {
    match frame.pixel(0, 0)[0] {
        2 => Screen::Loading,
        3 => Screen::Intro,
        4 => Screen::End,
        _ => Screen::Lobby,
    }
}

/// Blocks a call until the test opens it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: std::sync::Condvar,
}

impl Gate {
    fn wait(&self) {
        let g = lock(&self.open);
        drop(self.changed.wait_while(g, |open| !*open).unwrap());
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.changed.notify_all();
    }
}

#[derive(Default)]
struct World {
    screen: Mutex<Option<Screen>>,
    captures: Mutex<Vec<ThreadId>>,
    /// When set, the first capture announces itself and waits for the gate.
    capture_gate: Option<(Mutex<Option<Sender<()>>>, Gate)>,
}

struct Frames(Arc<World>);

impl FrameSource for Frames {
    fn capture(&mut self) -> Result<Option<RgbaFrame>, CaptureError> {
        let first = {
            let mut captures = lock(&self.0.captures);
            captures.push(std::thread::current().id());
            captures.len() == 1
        };
        if first && let Some((announce, gate)) = &self.0.capture_gate {
            if let Some(tx) = lock(announce).take() {
                tx.send(()).unwrap();
            }
            gate.wait();
        }
        Ok(lock(&self.0.screen).map(frame))
    }
}

type Lines = Box<dyn Fn(Screen, Roi, usize) -> Result<Vec<OcrLine>, OcrError> + Send + Sync>;
type Prepare = Box<dyn Fn(&str, &(dyn Fn(DownloadProgress) + Sync)) -> Result<(), OcrError> + Send + Sync>;

struct FakeEngine {
    lines: Lines,
    prepare: Prepare,
    map_reads: AtomicUsize,
    prepared: Mutex<Vec<String>>,
    disposed: AtomicUsize,
}

impl TextRecognizer for FakeEngine {
    fn recognize(&self, frame: &RgbaFrame, roi: Roi) -> Result<Vec<OcrLine>, OcrError> {
        let n = if roi == MAP_NAME_ROI {
            self.map_reads.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            0
        };
        (self.lines)(screen_of(frame), roi, n)
    }
}

impl OcrEngine for FakeEngine {
    fn prepare(&self, language: &str, on_progress: &(dyn Fn(DownloadProgress) + Sync)) -> Result<(), OcrError> {
        lock(&self.prepared).push(language.to_owned());
        (self.prepare)(language, on_progress)
    }

    fn dispose(&self) {
        self.disposed.fetch_add(1, Ordering::SeqCst);
    }
}

fn line(text: &str, confidence: f32) -> OcrLine {
    OcrLine {
        text: text.to_owned(),
        confidence,
    }
}

/// What the game prints: the intro title (map then realm) and the end screen button.
fn game_lines(screen: Screen, roi: Roi) -> Vec<OcrLine> {
    match (screen, roi) {
        (Screen::Intro, r) if r == MAP_NAME_ROI => {
            vec![line("FREDDY FAZBEAR'S PIZZA", 0.98), line("WITHERED ISLE", 0.97)]
        }
        (Screen::End, r) if r == ENDGAME_ROI => vec![line("CONTINUE", 0.99)],
        _ => vec![],
    }
}

fn engine() -> FakeEngine {
    FakeEngine {
        lines: Box::new(|screen, roi, _| Ok(game_lines(screen, roi))),
        prepare: Box::new(|_, _| Ok(())),
        map_reads: AtomicUsize::new(0),
        prepared: Mutex::default(),
        disposed: AtomicUsize::new(0),
    }
}

struct Rig {
    detector: MapDetector,
    world: Arc<World>,
    engine: Arc<FakeEngine>,
    settings: Arc<Mutex<DetectorSettings>>,
    events: Receiver<DetectorEvent>,
    photo: tempfile::TempDir,
}

fn rig_with(mode: DetectionMode, engine: FakeEngine, world: World) -> Rig {
    let world = Arc::new(world);
    *lock(&world.screen) = Some(Screen::Lobby);
    let engine = Arc::new(engine);
    let settings = Arc::new(Mutex::new(DetectorSettings {
        detection_mode: mode,
        detect_in_customs: true,
        endgame_detection: true,
        ocr_language: " eng ".into(),
    }));
    let (tx, events) = channel();
    let read_settings = Arc::clone(&settings);
    let photo = tempfile::tempdir().unwrap();
    let ms = Duration::from_millis;
    let mut config = MapDetectorConfig::new(
        Arc::clone(&engine) as Arc<dyn OcrEngine>,
        Box::new(Frames(Arc::clone(&world))),
        Arc::new(move || lock(&read_settings).clone()),
        Arc::new(move |e| drop(tx.send(e))),
    );
    config.photo_dir = Some(photo.path().to_owned());
    config.timings = Timings {
        idle_poll: ms(5),
        hunt_poll: ms(5),
        hunt_bar_poll: ms(5),
        hunt_backoff_poll: ms(5),
        hunt_ocr_window: ms(2000),
        hunt_timeout: ms(5000),
        match_poll: ms(5),
        bar_confirm_ticks: 2,
    };
    config.keybind_timings = KeybindTimings {
        poll: ms(5),
        burst: ms(2000),
    };
    Rig {
        detector: MapDetector::new(config),
        world,
        engine,
        settings,
        events,
        photo,
    }
}

fn rig(mode: DetectionMode) -> Rig {
    rig_with(mode, engine(), World::default())
}

impl Rig {
    fn show(&self, screen: Screen) {
        *lock(&self.world.screen) = Some(screen);
    }

    /// Next event satisfying `pred`, skipping the others.
    fn expect(&self, what: &str, pred: impl Fn(&DetectorEvent) -> bool) -> DetectorEvent {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(e) if pred(&e) => return e,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => panic!("no {what} event"),
            }
        }
    }

    /// Every event emitted within `QUIET`.
    fn drain(&self) -> Vec<DetectorEvent> {
        let deadline = Instant::now() + QUIET;
        let mut out = Vec::new();
        while let Ok(e) = self
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            out.push(e);
        }
        out
    }

    fn wait_state(&self, state: MachineState) {
        wait_until("machine state", || self.detector.machine_state() == Some(state));
    }
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn is_ready(e: &DetectorEvent) -> bool {
    matches!(e, DetectorEvent::ModelStatus(ModelStatus::Ready { .. }))
}

fn is_map(e: &DetectorEvent) -> bool {
    matches!(e, DetectorEvent::MapDetected(_))
}

#[test]
fn automatic_mode_detects_the_map_then_clears_it_on_the_end_screen() {
    let r = rig(DetectionMode::Automatic);
    r.detector.start_automatic().unwrap();
    assert!(r.detector.is_running());
    assert_eq!(
        r.expect("ready", is_ready),
        DetectorEvent::ModelStatus(ModelStatus::ready())
    );

    r.show(Screen::Loading);
    r.wait_state(MachineState::Hunting);
    r.show(Screen::Intro);
    // ASCII apostrophe removed, as upstream `show-map-command`.
    assert_eq!(
        r.expect("map", is_map),
        DetectorEvent::MapDetected("Withered Isle/Freddy Fazbears Pizza".into())
    );
    r.show(Screen::End);
    assert_eq!(
        r.expect("match end", |e| matches!(e, DetectorEvent::MatchEnded(_))),
        DetectorEvent::MatchEnded("end screen confident read: \"CONTINUE\" (0.99)".into())
    );
    r.wait_state(MachineState::Idle);
    // Prepared once, trimmed; the loop did not prepare again.
    assert_eq!(*lock(&r.engine.prepared), ["eng"]);

    r.detector.stop_automatic();
    assert!(!r.detector.is_running());
    assert_eq!(r.engine.disposed.load(Ordering::SeqCst), 1);
}

#[test]
fn start_is_idempotent_and_prepares_again() {
    let r = rig(DetectionMode::Automatic);
    r.detector.start_automatic().unwrap();
    r.expect("ready", is_ready);
    r.detector.start_automatic().unwrap();
    r.expect("second ready", is_ready);
    std::thread::sleep(QUIET);
    let threads: HashSet<ThreadId> = lock(&r.world.captures).iter().copied().collect();
    assert_eq!(threads.len(), 1, "a second start must not spawn a second loop");
}

#[test]
fn release_overlay_keeps_a_detected_map_when_the_match_ends() {
    let r = rig(DetectionMode::Automatic);
    r.detector.start_automatic().unwrap();
    r.show(Screen::Loading);
    r.wait_state(MachineState::Hunting);
    r.show(Screen::Intro);
    r.expect("map", is_map);
    r.detector.release_overlay();
    r.show(Screen::End);
    r.wait_state(MachineState::Idle);
    assert!(!r.drain().iter().any(|e| matches!(e, DetectorEvent::MatchEnded(_))));
}

#[test]
fn keybind_mode_reads_only_on_demand_and_reports_the_first_match() {
    let r = rig(DetectionMode::Keybind);
    r.show(Screen::Intro);
    r.detector.start_automatic().unwrap();
    r.expect("ready", is_ready);
    assert!(
        lock(&r.world.captures).is_empty(),
        "keybind mode has no background loop"
    );
    assert_eq!(r.detector.machine_state(), None);

    r.detector.trigger_keybind_detection();
    assert_eq!(
        r.expect("scanning", |e| matches!(e, DetectorEvent::KeybindStatus(_))),
        DetectorEvent::KeybindStatus(KeybindStatus::Scanning)
    );
    assert_eq!(
        r.expect("map", is_map),
        DetectorEvent::MapDetected("Withered Isle/Freddy Fazbears Pizza".into())
    );
    assert_eq!(
        r.expect("matched", |e| matches!(e, DetectorEvent::KeybindStatus(_))),
        DetectorEvent::KeybindStatus(KeybindStatus::Matched {
            key: "Withered Isle/Freddy Fazbear's Pizza".into(),
            reads: 1
        })
    );
}

#[test]
fn keybind_burst_without_a_title_reports_not_found() {
    let r = rig(DetectionMode::Keybind);
    r.detector.start_automatic().unwrap();
    r.detector.trigger_keybind_detection();
    let status = r.expect("not-found", |e| {
        matches!(e, DetectorEvent::KeybindStatus(KeybindStatus::NotFound { .. }))
    });
    let DetectorEvent::KeybindStatus(KeybindStatus::NotFound { reason, reads }) = status else {
        unreachable!()
    };
    assert_eq!(reason, REASON_NO_TITLE);
    assert!(reads.unwrap() > 1);
}

#[test]
fn hotkey_with_detection_off_asks_to_turn_it_on() {
    let r = rig(DetectionMode::Keybind);
    r.detector.trigger_keybind_detection();
    assert_eq!(
        r.expect("not-found", |_| true),
        DetectorEvent::KeybindStatus(KeybindStatus::NotFound {
            reason: REASON_DETECTION_OFF.into(),
            reads: None
        })
    );
}

#[test]
fn hotkey_in_automatic_mode_is_ignored() {
    let r = rig(DetectionMode::Automatic);
    r.detector.start_automatic().unwrap();
    r.detector.trigger_keybind_detection();
    assert!(!r.drain().iter().any(|e| matches!(e, DetectorEvent::KeybindStatus(_))));
}

#[test]
fn a_failed_preparation_is_reported_and_a_working_read_clears_it() {
    let mut e = engine();
    e.prepare = Box::new(|_, _| {
        Err(OcrError {
            code: OcrErrorCode::OcrModelDownloadFailed,
            model_id: Some("det".into()),
            message: "HTTP 404".into(),
        })
    });
    let r = rig_with(DetectionMode::Keybind, e, World::default());
    r.show(Screen::Intro);
    r.detector.start_automatic().unwrap();
    assert_eq!(
        r.expect("error", |e| matches!(e, DetectorEvent::ModelStatus(_))),
        DetectorEvent::ModelStatus(ModelStatus::Error {
            code: OcrErrorCode::OcrModelDownloadFailed,
            message: "Could not download the OCR model for your game language (HTTP 404). Detection will stay off until the download succeeds — check your connection and toggle auto-detect again.".into(),
        })
    );
    r.detector.trigger_keybind_detection();
    assert_eq!(
        r.expect("ready", |e| matches!(e, DetectorEvent::ModelStatus(_))),
        DetectorEvent::ModelStatus(ModelStatus::Ready {
            message: READY_MESSAGE.into()
        })
    );
}

#[test]
fn a_failed_keybind_read_reports_a_model_error_and_the_burst_goes_on() {
    let mut e = engine();
    e.lines = Box::new(|screen, roi, n| {
        if n == 1 {
            return Err(OcrError {
                code: OcrErrorCode::OcrWorkerFailed,
                model_id: None,
                message: "worker hiccup".into(),
            });
        }
        Ok(game_lines(screen, roi))
    });
    let r = rig_with(DetectionMode::Keybind, e, World::default());
    r.show(Screen::Intro);
    r.detector.start_automatic().unwrap();
    r.expect("ready", is_ready);
    r.detector.trigger_keybind_detection();
    assert_eq!(
        r.expect("error", |e| matches!(e, DetectorEvent::ModelStatus(_))),
        DetectorEvent::ModelStatus(ModelStatus::error_with(OcrErrorCode::OcrWorkerFailed, "worker hiccup"))
    );
    r.expect("map", is_map);
}

#[test]
fn download_progress_is_throttled() {
    let mut e = engine();
    e.prepare = Box::new(|_, progress| {
        for received in [50, 60, 70] {
            progress(DownloadProgress {
                model_id: "det".into(),
                received_bytes: received,
                total_bytes: 100,
            });
        }
        Ok(())
    });
    let r = rig_with(DetectionMode::Keybind, e, World::default());
    r.detector.start_automatic().unwrap();
    let mut statuses = vec![r.expect("status", |e| matches!(e, DetectorEvent::ModelStatus(_)))];
    statuses.push(r.expect("status", |e| matches!(e, DetectorEvent::ModelStatus(_))));
    assert_eq!(
        statuses,
        [
            DetectorEvent::ModelStatus(ModelStatus::Downloading {
                model_id: "det".into(),
                received_bytes: 50,
                total_bytes: 100,
                message: "Downloading the det OCR model… 50%".into(),
            }),
            DetectorEvent::ModelStatus(ModelStatus::ready()),
        ]
    );
}

#[test]
fn a_language_change_while_running_prepares_the_new_models_before_the_next_read() {
    let r = rig(DetectionMode::Keybind);
    r.show(Screen::Intro);
    r.detector.start_automatic().unwrap();
    r.expect("ready", is_ready);
    lock(&r.settings).ocr_language = "deu".into();
    r.detector.trigger_keybind_detection();
    r.expect("map", is_map);
    assert_eq!(*lock(&r.engine.prepared), ["eng", "deu"]);
}

#[test]
fn a_read_finishing_after_stop_reports_nothing_even_after_a_restart() {
    let gate = Arc::new(Gate::default());
    let (blocked_tx, blocked_rx) = channel::<()>();
    let blocked_tx = Mutex::new(Some(blocked_tx));
    let mut e = engine();
    let read_gate = Arc::clone(&gate);
    // The confirming read hangs until the test lets it finish.
    e.lines = Box::new(move |screen, roi, n| {
        if n == 2 {
            if let Some(tx) = lock(&blocked_tx).take() {
                tx.send(()).unwrap();
            }
            read_gate.wait();
        }
        Ok(game_lines(screen, roi))
    });
    let r = rig_with(DetectionMode::Automatic, e, World::default());
    r.detector.start_automatic().unwrap();
    r.show(Screen::Loading);
    r.wait_state(MachineState::Hunting);
    r.show(Screen::Intro);
    blocked_rx
        .recv_timeout(WAIT)
        .expect("the confirming read should be in flight");

    r.detector.stop_automatic();
    r.detector.start_automatic().unwrap();
    gate.open();
    assert!(!r.drain().iter().any(is_map), "the stale loop must not report a map");
    assert_eq!(r.engine.disposed.load(Ordering::SeqCst), 1);
}

#[test]
fn stop_then_start_leaves_exactly_one_loop_running() {
    let (announce_tx, announce_rx) = channel();
    let world = World {
        capture_gate: Some((Mutex::new(Some(announce_tx)), Gate::default())),
        ..World::default()
    };
    let r = rig_with(DetectionMode::Automatic, engine(), world);
    r.detector.start_automatic().unwrap();
    announce_rx
        .recv_timeout(WAIT)
        .expect("the first loop should be mid-capture");
    let first_loop = lock(&r.world.captures)[0];

    r.detector.stop_automatic();
    r.detector.start_automatic().unwrap();
    r.world.capture_gate.as_ref().unwrap().1.open();
    wait_until("captures by the new loop", || lock(&r.world.captures).len() > 5);
    std::thread::sleep(QUIET);

    let captures = lock(&r.world.captures);
    let after: HashSet<ThreadId> = captures[1..].iter().copied().collect();
    assert_eq!(after.len(), 1, "exactly one loop captures after the restart");
    assert!(!after.contains(&first_loop), "the stale loop ended after its capture");
}

#[test]
fn reloaded_realms_reach_the_running_matcher() {
    let mut e = engine();
    e.lines = Box::new(|_, roi, _| {
        Ok(if roi == MAP_NAME_ROI {
            vec![line("COAL TOWER", 0.99), line("Brand New Realm", 0.99)]
        } else {
            vec![]
        })
    });
    let r = rig_with(DetectionMode::Keybind, e, World::default());
    r.show(Screen::Intro);
    r.detector.start_automatic().unwrap();
    r.detector.trigger_keybind_detection();
    assert_eq!(r.expect("map", is_map), DetectorEvent::MapDetected("Coal Tower".into()));
    r.expect("burst end", |e| {
        matches!(e, DetectorEvent::KeybindStatus(KeybindStatus::Matched { .. }))
    });
    // The burst frees its slot right after reporting; a press before that would only extend it.
    std::thread::sleep(QUIET);

    std::fs::create_dir_all(r.photo.path().join("SomeCreator/Brand New Realm")).unwrap();
    r.detector.reload_realms();
    r.detector.trigger_keybind_detection();
    assert_eq!(
        r.expect("map", is_map),
        DetectorEvent::MapDetected("brand new realm/Coal Tower".into())
    );
}

#[test]
fn dropping_the_detector_stops_detection() {
    let r = rig(DetectionMode::Automatic);
    r.detector.start_automatic().unwrap();
    wait_until("a capture", || !lock(&r.world.captures).is_empty());
    let Rig {
        detector,
        world,
        engine,
        ..
    } = r;
    drop(detector);
    assert_eq!(engine.disposed.load(Ordering::SeqCst), 1);
    std::thread::sleep(QUIET);
    let n = lock(&world.captures).len();
    std::thread::sleep(QUIET);
    assert_eq!(lock(&world.captures).len(), n, "no capture after drop");
}

#[test]
fn settings_map_from_the_persisted_schema() {
    let mut s = Settings::default();
    assert_eq!(DetectorSettings::from(&s).language(), "all");
    s.ocr_language = "  chi_tra ".into();
    s.detection_mode = DetectionMode::Keybind;
    let d = DetectorSettings::from(&s);
    assert_eq!(d.language(), "chi_tra");
    assert_eq!(d.detection_mode, DetectionMode::Keybind);
    assert!(d.detect_in_customs && !d.endgame_detection);
    s.ocr_language = String::new();
    assert_eq!(DetectorSettings::from(&s).language(), "all");
}

#[test]
fn show_map_key_drops_only_the_ascii_apostrophe() {
    assert_eq!(
        show_map_key("Autohaven Wreckers/Wreckers' Yard"),
        "Autohaven Wreckers/Wreckers Yard"
    );
    assert_eq!(show_map_key("Azarov’s Resting Place "), "Azarov’s Resting Place");
}
