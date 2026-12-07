//! Port of upstream `test/map-detector/keybind-detector.test.js` on virtual time.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::ports::{OcrError, OcrErrorCode};
use crate::test_support::{FakeClock, Step, ms};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Gameplay,
    /// Only the intro carries the map title.
    Intro,
}

#[derive(Debug, Default)]
struct Calls {
    map_detected: Vec<String>,
    status: Vec<KeybindStatus>,
    errors: Vec<String>,
    recognize: usize,
}

type Shared = Arc<Mutex<(Screen, Calls)>>;

struct FakeDeps {
    world: Shared,
    capture: Box<dyn FnMut(Screen) -> Option<Screen>>,
    recognize: Box<dyn FnMut(Screen) -> Result<Option<MapMatch>, DetectorError>>,
}

impl BurstDeps for FakeDeps {
    type Frame = Screen;

    fn capture_frame(&mut self) -> Result<Option<Screen>, DetectorError> {
        let screen = self.world.lock().unwrap().0;
        Ok((self.capture)(screen))
    }

    fn recognize_map_text(&mut self, frame: &Screen) -> Result<Option<MapMatch>, DetectorError> {
        self.world.lock().unwrap().1.recognize += 1;
        (self.recognize)(*frame)
    }

    fn on_map_detected(&mut self, key: &str) {
        self.world.lock().unwrap().1.map_detected.push(key.to_owned());
    }

    fn on_status(&mut self, status: KeybindStatus) {
        self.world.lock().unwrap().1.status.push(status);
    }

    fn on_error(&mut self, error: &DetectorError) {
        self.world.lock().unwrap().1.errors.push(error.message());
    }
}

struct Harness {
    world: Shared,
    clock: Arc<FakeClock>,
    detector: KeybindDetector,
    deps: FakeDeps,
}

fn harness(burst_ms: u64) -> Harness {
    let world: Shared = Arc::new(Mutex::new((Screen::Gameplay, Calls::default())));
    let clock = FakeClock::new();
    let detector = KeybindDetector::new(
        Lifecycle::new(),
        Arc::clone(&clock) as Arc<dyn Clock>,
        KeybindTimings {
            poll: ms(5),
            burst: ms(burst_ms),
        },
    );
    let deps = FakeDeps {
        world: Arc::clone(&world),
        capture: Box::new(Some),
        recognize: Box::new(|frame| {
            Ok((frame == Screen::Intro).then(|| MapMatch::new(Some("MacMillan Estate"), "Coal Tower")))
        }),
    };
    Harness {
        world,
        clock,
        detector,
        deps,
    }
}

impl Harness {
    fn recognized(&self) -> usize {
        self.world.lock().unwrap().1.recognize
    }

    fn states(&self) -> Vec<&'static str> {
        self.world
            .lock()
            .unwrap()
            .1
            .status
            .iter()
            .map(|s| match s {
                KeybindStatus::Scanning => "scanning",
                KeybindStatus::Matched { .. } => "matched",
                KeybindStatus::NotFound { .. } => "not-found",
            })
            .collect()
    }

    fn map_detected(&self) -> Vec<String> {
        self.world.lock().unwrap().1.map_detected.clone()
    }
}

fn worker_error(message: &str) -> DetectorError {
    OcrError {
        code: OcrErrorCode::OcrWorkerFailed,
        model_id: None,
        message: message.to_owned(),
    }
    .into()
}

#[test]
fn does_nothing_until_the_key_is_pressed() {
    let h = harness(60);
    h.detector.start();
    h.clock.advance(ms(30));
    assert_eq!(h.recognized(), 0);
}

#[test]
fn a_press_reads_until_the_title_shows_and_reports_the_first_match() {
    let mut h = harness(1000);
    h.detector.start();
    let burst = h.detector.trigger().unwrap();
    let (w1, w2) = (Arc::clone(&h.world), Arc::clone(&h.world));
    h.clock.set_script([
        Step::wait_for("2 reads", move || w1.lock().unwrap().1.recognize >= 2),
        Step::act(move || w2.lock().unwrap().0 = Screen::Intro),
    ]);
    burst.run(&mut h.deps);
    assert!(h.clock.script_done());
    assert_eq!(h.map_detected(), ["MacMillan Estate/Coal Tower"]);
    assert_eq!(h.states(), ["scanning", "matched"]);
    assert_eq!(
        h.world.lock().unwrap().1.status[1],
        KeybindStatus::Matched {
            key: "MacMillan Estate/Coal Tower".into(),
            reads: 3
        }
    );
    let reads = h.recognized();
    h.clock.advance(ms(30));
    assert_eq!(h.recognized(), reads, "the burst stops after a match");
    assert!(!h.detector.scanning());
}

#[test]
fn a_burst_with_no_title_times_out() {
    let mut h = harness(60);
    h.detector.start();
    h.detector.trigger().unwrap().run(&mut h.deps);
    assert_eq!(h.states(), ["scanning", "not-found"]);
    assert_eq!(h.map_detected(), Vec::<String>::new());
    assert!(!h.detector.scanning());
    let reads = h.recognized();
    assert_eq!(
        h.world.lock().unwrap().1.status[1],
        KeybindStatus::NotFound {
            reason: "no map title seen".into(),
            reads: Some(u32::try_from(reads).unwrap())
        }
    );
    h.clock.advance(ms(30));
    assert_eq!(h.recognized(), reads, "no reads after the burst ends");
}

#[test]
fn a_press_during_a_burst_extends_it_instead_of_starting_a_second_loop() {
    let mut h = harness(50);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let (clock, flying, max) = (Arc::clone(&h.clock), Arc::clone(&in_flight), Arc::clone(&max_in_flight));
    h.deps.recognize = Box::new(move |_| {
        let now = flying.fetch_add(1, Ordering::SeqCst) + 1;
        max.fetch_max(now, Ordering::SeqCst);
        clock.advance(ms(1));
        flying.fetch_sub(1, Ordering::SeqCst);
        Ok(None)
    });
    h.detector.start();
    let started_at = h.clock.now();
    let burst = h.detector.trigger().unwrap();
    let detector = h.detector.clone();
    h.clock.set_script([
        Step::sleep(35),
        Step::act(move || {
            assert!(
                detector.trigger().is_none(),
                "a second press must not start a second burst"
            );
        }),
    ]);
    burst.run(&mut h.deps);
    assert!(h.clock.script_done());
    assert_eq!(h.states(), ["scanning", "not-found"]);
    assert!(
        h.clock.now().saturating_sub(started_at) >= ms(80),
        "the second press pushed the deadline out"
    );
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(h.states().iter().filter(|s| **s == "scanning").count(), 1);
}

#[test]
fn stop_during_an_in_flight_read_reports_nothing() {
    let mut h = harness(60);
    let detector = h.detector.clone();
    h.deps.recognize = Box::new(move |_| {
        detector.stop();
        Ok(Some(MapMatch::new(None, "Coal Tower")))
    });
    h.detector.start();
    h.detector.trigger().unwrap().run(&mut h.deps);
    h.clock.advance(ms(20));
    assert_eq!(h.map_detected(), Vec::<String>::new());
    assert_eq!(h.states(), ["scanning"]);
}

#[test]
fn a_press_while_stopped_is_ignored() {
    let h = harness(60);
    assert!(h.detector.trigger().is_none());
    h.clock.advance(ms(20));
    assert_eq!(h.recognized(), 0);
}

#[test]
fn a_missing_game_window_is_reported_not_retried_forever() {
    let mut h = harness(60);
    h.deps.capture = Box::new(|_| None);
    h.detector.start();
    h.detector.trigger().unwrap().run(&mut h.deps);
    assert_eq!(h.recognized(), 0);
    assert!(!h.detector.scanning());
    assert_eq!(
        h.world.lock().unwrap().1.status,
        [
            KeybindStatus::Scanning,
            KeybindStatus::NotFound {
                reason: "Dead by Daylight window not found".into(),
                reads: Some(0)
            }
        ]
    );
}

#[test]
fn a_failing_read_does_not_end_the_burst() {
    let mut h = harness(1000);
    let n = Arc::new(AtomicUsize::new(0));
    h.deps.recognize = Box::new(move |_| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(worker_error("worker hiccup"));
        }
        Ok(Some(MapMatch::new(None, "Coal Tower")))
    });
    h.detector.start();
    h.detector.trigger().unwrap().run(&mut h.deps);
    assert_eq!(h.map_detected(), ["Coal Tower"]);
    assert_eq!(h.world.lock().unwrap().1.errors, ["worker hiccup"]);
}

// Beyond upstream: the slot bookkeeping across stop/start.

#[test]
fn a_stopped_then_rearmed_detector_starts_a_fresh_burst() {
    let mut h = harness(60);
    h.detector.start();
    let stale = h.detector.trigger().unwrap();
    assert!(h.detector.scanning());
    h.detector.stop();
    assert!(!h.detector.scanning());
    h.detector.start();
    let fresh = h.detector.trigger().expect("stop cleared the burst in progress");
    stale.run(&mut h.deps);
    assert!(
        h.detector.scanning(),
        "the stale burst must not free the fresh one's slot"
    );
    assert_eq!(h.states(), ["scanning"], "a stale burst reports nothing past its start");
    drop(fresh);
    assert!(!h.detector.scanning());
}
