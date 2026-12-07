//! End to end: the real PP-OCRv5 engine behind the real detection components, on the upstream
//! screenshots. Ports `test/map-detector/{endgame-detector,lobby-classifier,ocr-pipeline}.test.js`
//! and `scripts/detector-test.js` (`docs/upstream/detection.md` §12 and §14.5-14.7).
//!
//! Same environment as `fixtures.rs`:
//!
//! - fixtures: `$DBD_FIXTURES_DIR`, default `<workspace>/../dbd-map-overlay-upstream/test/fixtures/map-detector`;
//! - models: `$DBD_OCR_MODELS_DIR`, default `<workspace>/target/ocr-models`.
//!
//! When either is missing each test prints why and passes without checking anything.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dbd_core::settings::DetectionMode;
use dbd_detector::lobby_classifier::is_custom_lobby;
use dbd_detector::{
    CaptureError, DetectorEvent, DetectorSettings, EndgameDetector, FrameSource, MapDetector, MapDetectorConfig,
    MapMatch, ModelStatus, OcrEngine, OcrMatcher, RealmKeys, RgbaFrame, Roi, TextRecognizer, Timings,
};
use dbd_ocr::{ModelStore, PaddleOcr, RecognitionKey};
use image::RgbaImage;
use image::imageops::{self, FilterType};
use indexmap::IndexMap;

/// Every fixture is an English client capture.
const FIXTURE_LANGUAGE: &str = "eng";
const FORGOTTEN_RUINS: &str = "map-name-crop-forgotten-ruins.png";
const FREDDY: &str = "map-name-crop-freddy-fazbears-pizza.png";
const LOADING_100: &str = "loading-screen-100.png";
const LOADING_70: &str = "loading-screen-70.png";
const ENDGAME_SCOREBOARD: &str = "endgame-public-scoreboard.png";
/// Upper bound of the scripted scenario (upstream: 60 s).
const SCENARIO_TIMEOUT: Duration = Duration::from_secs(120);

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir_from_env(var: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map_or(default, PathBuf::from)
}

fn fixtures_dir() -> PathBuf {
    dir_from_env(
        "DBD_FIXTURES_DIR",
        workspace_root().join("../dbd-map-overlay-upstream/test/fixtures/map-detector"),
    )
}

fn models_dir() -> PathBuf {
    dir_from_env("DBD_OCR_MODELS_DIR", workspace_root().join("target/ocr-models"))
}

/// Why the tests cannot run, or `None` when fixtures and models are there.
fn skip_reason() -> Option<String> {
    let fixtures = fixtures_dir();
    if !fixtures.join(FORGOTTEN_RUINS).is_file() {
        return Some(format!(
            "fixtures missing from {} (set DBD_FIXTURES_DIR)",
            fixtures.display()
        ));
    }
    let store = ModelStore::new(models_dir());
    let missing: Vec<String> = RecognitionKey::Latin
        .assets()
        .iter()
        .filter(|asset| !store.has(asset))
        .map(|asset| asset.id.to_string())
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "OCR models missing from {dir} ({}); run `cargo run --release -p dbd-ocr --example ocr_test -- <image> --lang=all --models-dir={dir}` once, or point DBD_OCR_MODELS_DIR at existing models",
            missing.join(", "),
            dir = models_dir().display(),
        )
    })
}

macro_rules! require_models {
    () => {
        if let Some(reason) = skip_reason() {
            eprintln!("skipped: {reason}");
            return;
        }
    };
}

fn load_image(name: &str) -> RgbaImage {
    image::open(fixtures_dir().join(name))
        .unwrap_or_else(|e| panic!("fixture {name} decodes: {e}"))
        .to_rgba8()
}

fn frame_of(image: RgbaImage) -> RgbaFrame {
    let (width, height) = image.dimensions();
    RgbaFrame::new(width, height, image.into_raw()).expect("non-empty frame")
}

fn load_fixture(name: &str) -> RgbaFrame {
    frame_of(load_image(name))
}

/// One engine shared by the tests, like upstream's module-level service.
fn shared_engine() -> &'static PaddleOcr {
    static ENGINE: OnceLock<PaddleOcr> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let ocr = PaddleOcr::new(models_dir());
        ocr.prepare(FIXTURE_LANGUAGE, &|_| {}).expect("models load");
        ocr
    })
}

fn english_endgame() -> EndgameDetector {
    EndgameDetector::new(Vec::<String>::new())
}

#[test]
fn endgame_screens_are_seen_and_read_confidently() {
    require_models!();
    let detector = english_endgame();
    for name in [
        "endgame-public-scoreboard",
        "endgame-public-bloodpoints",
        "endgame-custom-scoreboard",
        "endgame-public-grade",
        "endgame-public-level",
    ] {
        let reading = detector
            .detect(shared_engine(), &load_fixture(&format!("{name}.png")))
            .unwrap();
        eprintln!("endgame {name}: {reading:?}");
        assert!(reading.seen && reading.confident, "{name}: {reading:?}");
    }
}

#[test]
fn other_screens_are_not_taken_for_the_end_of_a_match() {
    require_models!();
    let detector = english_endgame();
    for name in [
        "lobby-public",
        "gameplay-100",
        "gameplay-public-2",
        "offering-screen",
        "loading-screen-100",
        "loading-screen-70",
        "lobby-custom",
        "menu-open",
    ] {
        let reading = detector
            .detect(shared_engine(), &load_fixture(&format!("{name}.png")))
            .unwrap();
        eprintln!("endgame {name}: {reading:?}");
        assert!(!reading.seen, "{name}: {reading:?}");
    }
}

// Upstream also renders "CONTINUE" / "CONTINUED" (36 px white on #111111, centred at (1700,1050) of a
// 1920x1080 frame) as an SVG to check the whole-word match. The dependency tree has no text renderer
// (no ab_glyph / fontdue / resvg / imageproc, and no font file to feed one), so that synthetic case is
// not ported; the whole-word rule is covered on scripted lines by the unit tests in `endgame.rs`.

#[test]
fn custom_lobbies_are_recognised_from_their_roster() {
    require_models!();
    for name in [
        "lobby-custom",
        "lobby-custom-killer-2",
        "lobby-custom-survivor",
        "lobby-custom-one-player",
    ] {
        let custom = is_custom_lobby(shared_engine(), &load_fixture(&format!("{name}.png"))).unwrap();
        assert!(custom, "{name} must be a custom lobby");
    }
}

#[test]
fn public_screens_are_not_custom_lobbies() {
    require_models!();
    for name in [
        "lobby-public",
        "gameplay-public-2",
        "gameplay-100",
        "endgame-public-scoreboard",
        "endgame-custom-scoreboard",
        "menu-open",
    ] {
        let custom = is_custom_lobby(shared_engine(), &load_fixture(&format!("{name}.png"))).unwrap();
        assert!(!custom, "{name} must not be a custom lobby");
    }
}

/// `lowercase(key) -> value` for both tables, as upstream `ocr-pipeline.test.js`.
fn matcher(maps: &[&str], realms: &[&str]) -> OcrMatcher {
    let table: IndexMap<String, String> = maps.iter().map(|map| (map.to_lowercase(), (*map).to_owned())).collect();
    OcrMatcher::new(table.clone(), table, RealmKeys::new(realms.iter().copied()))
}

fn read_whole_frame(name: &str) -> Vec<dbd_detector::OcrLine> {
    shared_engine().recognize(&load_fixture(name), Roi::FULL).unwrap()
}

#[test]
fn pipeline_reads_a_freddy_fazbears_pizza_crop() {
    require_models!();
    let lines = read_whole_frame(FREDDY);
    let found = matcher(&["Freddy Fazbear's Pizza"], &["withered isle"]).match_ocr_lines(&lines);
    assert_eq!(
        found,
        Some(MapMatch::new(Some("withered isle"), "Freddy Fazbear's Pizza")),
        "{lines:?}"
    );
}

#[test]
fn pipeline_reads_a_forgotten_ruins_crop() {
    require_models!();
    let lines = read_whole_frame(FORGOTTEN_RUINS);
    let found = matcher(&["Forgotten Ruins"], &["the decimated borgo"]).match_ocr_lines(&lines);
    assert_eq!(
        found,
        Some(MapMatch::new(Some("the decimated borgo"), "Forgotten Ruins")),
        "{lines:?}"
    );
}

#[test]
fn pipeline_does_not_match_loading_screen_tips() {
    require_models!();
    let lines = read_whole_frame(LOADING_70);
    let found = matcher(&["Forgotten Ruins", "Freddy Fazbear's Pizza"], &["withered isle"]).match_ocr_lines(&lines);
    assert_eq!(found, None, "{lines:?}");
}

/// Upstream `mapIntroFrame()`: the loading screen with the title band of the crop pasted where the
/// game prints it, and the bottom quarter (where the loading bar is detected) blacked out.
fn map_intro_frame() -> RgbaFrame {
    let mut base = load_image(LOADING_100);
    let source = load_image(FORGOTTEN_RUINS);
    let (width, height) = base.dimensions();
    let (source_width, source_height) = source.dimensions();
    let scaled = |value: u32, factor: f64| (f64::from(value) * factor).round() as u32;

    let band = imageops::crop_imm(
        &source,
        scaled(source_width, 0.04),
        scaled(source_height, 0.50),
        scaled(source_width, 0.65),
        scaled(source_height, 0.24),
    )
    .to_image();
    let title = imageops::resize(&band, scaled(width, 0.45), scaled(height, 0.065), FilterType::Lanczos3);
    imageops::replace(
        &mut base,
        &title,
        i64::from(scaled(width, 0.03)),
        i64::from(scaled(height, 0.665)),
    );

    let bar_band_top = (f64::from(height) * 0.75).floor() as u32;
    for y in bar_band_top..height {
        for x in 0..width {
            base.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
        }
    }
    frame_of(base)
}

/// Yields `frames` one capture at a time, then the last one for ever (upstream `frames[min(i, last)]`).
struct ScriptedFrames {
    frames: Vec<RgbaFrame>,
    captured: usize,
}

impl FrameSource for ScriptedFrames {
    fn capture(&mut self) -> Result<Option<RgbaFrame>, CaptureError> {
        let index = self.captured.min(self.frames.len() - 1);
        self.captured += 1;
        Ok(Some(self.frames[index].clone()))
    }
}

/// Production timings are tuned for a person at a keyboard: poll fast, keep the windows generous.
const FAST_TIMINGS: Timings = Timings {
    idle_poll: Duration::from_millis(5),
    hunt_poll: Duration::from_millis(5),
    hunt_bar_poll: Duration::from_millis(5),
    hunt_backoff_poll: Duration::from_millis(5),
    hunt_ocr_window: Duration::from_secs(60),
    hunt_timeout: Duration::from_secs(120),
    match_poll: Duration::from_millis(5),
    bar_confirm_ticks: 2,
};

fn next_event(events: &Receiver<DetectorEvent>, deadline: Instant) -> Option<DetectorEvent> {
    events
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
}

#[test]
fn scripted_match_is_detected_and_ended_by_the_real_engine() {
    require_models!();
    let loading = load_fixture(LOADING_100);
    let intro = map_intro_frame();
    let endgame = load_fixture(ENDGAME_SCOREBOARD);
    let frames = [&loading, &loading, &loading, &intro, &intro, &intro, &endgame, &endgame]
        .into_iter()
        .cloned()
        .collect();

    let engine = Arc::new(PaddleOcr::new(models_dir()));
    let (sender, events) = channel();
    let sender = Mutex::new(sender);
    let settings = DetectorSettings {
        detection_mode: DetectionMode::Automatic,
        detect_in_customs: true,
        endgame_detection: true,
        ocr_language: FIXTURE_LANGUAGE.to_owned(),
    };
    let mut config = MapDetectorConfig::new(
        Arc::clone(&engine) as Arc<dyn OcrEngine>,
        Box::new(ScriptedFrames { frames, captured: 0 }),
        Arc::new(move || settings.clone()),
        Arc::new(move |event| {
            let _ = sender.lock().unwrap().send(event);
        }),
    );
    config.timings = FAST_TIMINGS;

    let detector = MapDetector::new(config);
    detector.start_automatic().unwrap();

    let deadline = Instant::now() + SCENARIO_TIMEOUT;
    let (mut detected, mut ended, mut ready) = (None, None, false);
    while (detected.is_none() || ended.is_none() || !ready)
        && let Some(event) = next_event(&events, deadline)
    {
        eprintln!("detector event: {event:?}");
        match event {
            DetectorEvent::MapDetected(map) => detected = detected.or(Some(map)),
            DetectorEvent::MatchEnded(reason) => ended = ended.or(Some(reason)),
            DetectorEvent::ModelStatus(ModelStatus::Ready { .. }) => ready = true,
            _ => {}
        }
    }
    detector.stop_automatic();
    let extra_ends = events
        .try_iter()
        .filter(|event| matches!(event, DetectorEvent::MatchEnded(_)))
        .count();

    // The synthesised intro carries the map title only, so the key is the bare map name.
    assert_eq!(detected.as_deref(), Some("Forgotten Ruins"));
    assert!(ended.is_some(), "the end screen must clear the overlay");
    assert_eq!(extra_ends, 0, "the match must end exactly once");
    assert!(ready, "the models must report ready");
}
