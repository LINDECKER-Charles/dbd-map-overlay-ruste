//! Port of upstream `test/map-detector/detection-state-machine.test.js`, one
//! test per upstream test, on virtual time (see `test_support`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

use super::*;
use crate::clock::Lifecycle;
use crate::ports::CaptureError;
use crate::test_support::{FakeClock, Step, ms};

/// What the fake game shows; the test switches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Lobby,
    Gameplay,
    /// Loading bar, never the map title.
    Loading,
    /// The map title, no bar.
    Intro,
    End,
}

#[derive(Debug, Default)]
struct Calls {
    map_detected: Vec<String>,
    match_ended: Vec<String>,
    recognize: usize,
}

#[derive(Debug)]
struct World {
    screen: Screen,
    calls: Calls,
}

type Shared = Arc<Mutex<World>>;

/// Each dependency answers from the frame it is handed, so results do not
/// depend on how often the machine calls it.
struct FakeDeps {
    world: Shared,
    capture: Box<dyn FnMut(Screen) -> Result<Option<Screen>, DetectorError>>,
    bar: Box<dyn FnMut(Screen) -> bool>,
    custom: Box<dyn FnMut() -> bool>,
    recognize: Box<dyn FnMut(Screen) -> Option<MapMatch>>,
    endgame: Box<dyn FnMut(Screen) -> EndgameReading>,
    detect_in_customs: Box<dyn FnMut() -> bool>,
    endgame_enabled: Box<dyn FnMut() -> bool>,
}

impl std::fmt::Debug for FakeDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FakeDeps")
    }
}

impl MachineDeps for FakeDeps {
    type Frame = Screen;

    fn capture_frame(&mut self) -> Result<Option<Screen>, DetectorError> {
        let screen = self.world.lock().unwrap().screen;
        (self.capture)(screen)
    }

    fn has_filled_progress_bar(&mut self, frame: &Screen) -> Result<bool, DetectorError> {
        Ok((self.bar)(*frame))
    }

    fn is_custom_lobby(&mut self, _: &Screen) -> Result<bool, DetectorError> {
        Ok((self.custom)())
    }

    fn recognize_map_text(&mut self, frame: &Screen) -> Result<Option<MapMatch>, DetectorError> {
        self.world.lock().unwrap().calls.recognize += 1;
        Ok((self.recognize)(*frame))
    }

    fn detect_endgame(&mut self, frame: &Screen) -> Result<EndgameReading, DetectorError> {
        Ok((self.endgame)(*frame))
    }

    fn on_map_detected(&mut self, key: &str) {
        self.world.lock().unwrap().calls.map_detected.push(key.to_owned());
    }

    fn on_match_ended(&mut self, reason: &str) {
        self.world.lock().unwrap().calls.match_ended.push(reason.to_owned());
    }

    fn detect_in_customs(&mut self) -> bool {
        (self.detect_in_customs)()
    }

    fn endgame_enabled(&mut self) -> bool {
        (self.endgame_enabled)()
    }
}

fn reading(seen: bool, confident: bool, text: &str) -> EndgameReading {
    EndgameReading {
        seen,
        confident,
        text: text.to_owned(),
    }
}

/// Upstream `buildDeps` defaults.
struct Harness {
    world: Shared,
    clock: Arc<FakeClock>,
    life: Lifecycle,
    deps: FakeDeps,
    timings: Timings,
}

impl Harness {
    fn new() -> Self {
        let world = Arc::new(Mutex::new(World {
            screen: Screen::Lobby,
            calls: Calls::default(),
        }));
        let deps = FakeDeps {
            world: Arc::clone(&world),
            capture: Box::new(|screen| Ok(Some(screen))),
            bar: Box::new(|frame| frame == Screen::Loading),
            custom: Box::new(|| false),
            recognize: Box::new(|frame| (frame == Screen::Intro).then(|| MapMatch::new(None, "Blood Lodge"))),
            endgame: Box::new(|frame| {
                if frame == Screen::End {
                    reading(true, true, "\"CONTINUE\" (0.99)")
                } else {
                    EndgameReading::default()
                }
            }),
            detect_in_customs: Box::new(|| true),
            endgame_enabled: Box::new(|| true),
        };
        let timings = Timings {
            idle_poll: ms(5),
            hunt_poll: ms(5),
            hunt_bar_poll: ms(5),
            hunt_backoff_poll: ms(5),
            hunt_ocr_window: ms(40),
            hunt_timeout: ms(5000),
            match_poll: ms(5),
            bar_confirm_ticks: 2,
        };
        Self {
            world,
            clock: FakeClock::new(),
            life: Lifecycle::new(),
            deps,
            timings,
        }
    }

    /// Starts the machine, plays `script` while it runs, then stops it.
    fn run(self, script: impl FnOnce(&Ctx) -> Vec<Step>) -> Shared {
        let token = self.life.start().unwrap();
        let mut sm = DetectionStateMachine::new(self.deps, self.timings);
        let ctx = Ctx::new(&self.world, &self.life, sm.handle());
        let mut steps = script(&ctx);
        let life = self.life.clone();
        steps.push(Step::act(move || life.stop()));
        self.clock.set_script(steps);
        sm.run(&token, &*self.clock);
        assert!(
            self.clock.script_done(),
            "the loop stopped before the test body completed"
        );
        self.world
    }
}

/// What a scripted test body can see and do while the machine runs.
struct Ctx {
    world: Shared,
    handle: MachineHandle,
    life: Lifecycle,
}

impl Ctx {
    fn new(world: &Shared, life: &Lifecycle, handle: MachineHandle) -> Self {
        Self {
            world: Arc::clone(world),
            handle,
            life: life.clone(),
        }
    }

    fn screen(&self, screen: Screen) -> Step {
        let world = Arc::clone(&self.world);
        Step::act(move || world.lock().unwrap().screen = screen)
    }

    fn wait_state(&self, state: MachineState) -> Step {
        self.wait_state_within(state, 500)
    }

    fn wait_state_within(&self, state: MachineState, timeout: u64) -> Step {
        let handle = self.handle.clone();
        Step::wait_for_within("machine state", timeout, move || handle.state() == state)
    }

    fn assert_state(&self, state: MachineState) -> Step {
        let handle = self.handle.clone();
        Step::act(move || assert_eq!(handle.state(), state))
    }

    fn recognized(&self) -> impl Fn() -> usize + Send + 'static {
        let world = Arc::clone(&self.world);
        move || world.lock().unwrap().calls.recognize
    }

    /// Loading screen, then the intro title: the detector confirms "Blood Lodge".
    fn play_intro(&self) -> Vec<Step> {
        vec![
            self.screen(Screen::Loading),
            self.wait_state(MachineState::Hunting),
            self.screen(Screen::Intro),
            self.wait_state(MachineState::MatchActive),
            self.screen(Screen::Gameplay),
            Step::sleep(30),
        ]
    }
}

fn calls(world: &Shared) -> std::sync::MutexGuard<'_, World> {
    world.lock().unwrap()
}

fn counter() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

fn bump(c: &AtomicUsize) -> usize {
    c.fetch_add(1, Ordering::SeqCst) + 1
}

#[test]
fn stays_idle_while_no_loading_bar_is_detected() {
    Harness::new().run(|c| vec![Step::sleep(50), c.assert_state(MachineState::Idle)]);
}

#[test]
fn loading_bar_enters_hunting_and_the_intro_title_confirmed_on_2_reads_fires_on_map_detected() {
    let world = Harness::new().run(|c| {
        let mut s = c.play_intro();
        s.push(c.assert_state(MachineState::MatchActive));
        s
    });
    let w = calls(&world);
    assert_eq!(w.calls.map_detected, ["Blood Lodge"]);
    assert!(
        w.calls.recognize >= 2,
        "expected at least 2 consecutive OCR reads before confirming"
    );
}

#[test]
fn a_loading_bar_seen_on_a_single_tick_does_not_start_a_hunt() {
    let mut h = Harness::new();
    let reads = counter();
    h.deps.bar = Box::new(move |_| bump(&reads) == 1);
    let world = h.run(|c| vec![Step::sleep(60), c.assert_state(MachineState::Idle)]);
    assert_eq!(calls(&world).calls.recognize, 0);
}

#[test]
fn bar_confirm_ticks_sets_how_many_consecutive_sightings_start_a_hunt() {
    let mut h = Harness::new();
    h.timings.bar_confirm_ticks = 3;
    let reads = counter();
    // Two sightings, a gap, two more: never three in a row.
    h.deps.bar = Box::new(move |_| [1, 2, 4, 5].contains(&bump(&reads)));
    h.run(|c| vec![Step::sleep(80), c.assert_state(MachineState::Idle)]);
}

#[test]
fn no_ocr_runs_while_the_loading_bar_is_still_on_screen() {
    let mut h = Harness::new();
    h.timings.hunt_ocr_window = ms(5000);
    let world = h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            Step::sleep(60),
            c.assert_state(MachineState::Hunting),
        ]
    });
    assert_eq!(calls(&world).calls.recognize, 0);
}

#[test]
fn a_single_tick_ocr_misread_does_not_fire_on_map_detected() {
    let mut h = Harness::new();
    let mut results = VecDeque::from([
        MapMatch::new(None, "Wrong Map"),
        MapMatch::new(Some("Autohaven Wreckers"), "Blood Lodge"),
        MapMatch::new(Some("Autohaven Wreckers"), "Blood Lodge"),
    ]);
    h.deps.recognize = Box::new(move |frame| {
        (frame == Screen::Intro).then(|| {
            if results.len() > 1 {
                results.pop_front()
            } else {
                results.front().cloned()
            }
        })?
    });
    let world = h.run(Ctx::play_intro);
    assert_eq!(calls(&world).calls.map_detected, ["Autohaven Wreckers/Blood Lodge"]);
}

#[test]
fn a_hunt_with_no_title_ends_hunt_ocr_window_after_the_bar_went_away() {
    let mut h = Harness::new();
    h.timings.hunt_timeout = ms(10_000);
    h.timings.hunt_ocr_window = ms(30);
    let world = h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            c.screen(Screen::Gameplay),
            c.wait_state_within(MachineState::MatchActive, 300),
        ]
    });
    assert_eq!(calls(&world).calls.map_detected, Vec::<String>::new());
}

#[test]
fn the_bar_coming_back_during_a_hunt_reopens_the_ocr_window() {
    let mut h = Harness::new();
    h.timings.hunt_ocr_window = ms(60);
    h.run(|c| {
        let mut s = vec![c.screen(Screen::Loading), c.wait_state(MachineState::Hunting)];
        // The bar flickers off and back on for longer than one OCR window in total.
        for _ in 0..4 {
            s.extend([
                c.screen(Screen::Gameplay),
                Step::sleep(30),
                c.screen(Screen::Loading),
                Step::sleep(15),
            ]);
        }
        s.push(c.assert_state(MachineState::Hunting));
        s
    });
}

#[test]
fn hunt_timeout_caps_a_hunt_even_while_the_bar_stays_up() {
    let mut h = Harness::new();
    h.timings.hunt_timeout = ms(40);
    h.timings.hunt_ocr_window = ms(5000);
    let world = h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            c.wait_state_within(MachineState::MatchActive, 300),
        ]
    });
    assert_eq!(calls(&world).calls.recognize, 0);
}

#[test]
fn after_a_hunt_that_found_no_map_the_next_hunt_reads_at_hunt_backoff_poll() {
    let mut h = Harness::new();
    h.timings.hunt_poll = ms(2);
    h.timings.hunt_bar_poll = ms(2);
    h.timings.hunt_backoff_poll = ms(200);
    h.timings.hunt_ocr_window = ms(60);
    h.run(|c| {
        let fast = counter();
        let before = counter();
        let (read1, read2, read3) = (c.recognized(), c.recognized(), c.recognized());
        let (fast_w, fast_r, before_w) = (Arc::clone(&fast), fast, Arc::clone(&before));
        vec![
            // First hunt: no title, full-speed reads, times out.
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            c.screen(Screen::Gameplay),
            Step::sleep(30),
            Step::act(move || fast_w.store(read1(), Ordering::SeqCst)),
            c.wait_state_within(MachineState::MatchActive, 300),
            Step::act(move || {
                let fast = fast_r.load(Ordering::SeqCst);
                assert!(fast >= 3, "first hunt should read at full speed, saw {fast}");
            }),
            // Second hunt (a fresh bar mid-match): backed off.
            Step::sleep(20),
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            Step::act(move || before_w.store(read2(), Ordering::SeqCst)),
            c.screen(Screen::Gameplay),
            Step::sleep(30),
            Step::act(move || {
                let backed_off = read3() - before.load(Ordering::SeqCst);
                assert!(backed_off <= 1, "backed-off hunt read {backed_off} times in 30 ms");
            }),
        ]
    });
}

#[test]
fn match_active_polls_for_the_endgame_screen_and_returns_to_idle() {
    let mut h = Harness::new();
    h.deps.endgame = Box::new(|frame| reading(frame == Screen::End, false, ""));
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([c.screen(Screen::End), c.wait_state(MachineState::Idle)]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended.len(), 1);
}

#[test]
fn a_single_confident_endgame_read_clears_the_overlay_immediately() {
    let mut h = Harness::new();
    let endgame_reads = counter();
    let reads = Arc::clone(&endgame_reads);
    h.deps.endgame = Box::new(move |frame| {
        if frame != Screen::End {
            return EndgameReading::default();
        }
        bump(&reads);
        reading(true, true, "")
    });
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([c.screen(Screen::End), c.wait_state(MachineState::Idle)]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended.len(), 1);
    assert_eq!(
        endgame_reads.load(Ordering::SeqCst),
        1,
        "a confident read must end the match on the spot"
    );
}

#[test]
fn a_single_spurious_low_confidence_endgame_read_does_not_clear_the_overlay() {
    let mut h = Harness::new();
    let spurious = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&spurious);
    h.deps.endgame = Box::new(move |_| reading(seen.swap(false, Ordering::SeqCst), false, ""));
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([
            Step::act(move || spurious.store(true, Ordering::SeqCst)),
            Step::sleep(60),
            c.assert_state(MachineState::MatchActive),
        ]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended, Vec::<String>::new());
}

#[test]
fn two_consecutive_low_confidence_endgame_reads_clear_the_overlay_even_after_a_spurious_one() {
    let mut h = Harness::new();
    let script = Arc::new(Mutex::new(VecDeque::<bool>::new()));
    let reads = Arc::clone(&script);
    h.deps.endgame = Box::new(move |_| reading(reads.lock().unwrap().pop_front().unwrap_or(false), false, ""));
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([
            Step::act(move || *script.lock().unwrap() = VecDeque::from([true, false, true, true])),
            c.wait_state(MachineState::Idle),
        ]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended.len(), 1);
}

#[test]
fn match_active_detects_a_fresh_loading_screen_and_goes_straight_to_hunting() {
    let mut h = Harness::new();
    h.deps.endgame = Box::new(|_| EndgameReading::default());
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([c.screen(Screen::Loading), c.wait_state(MachineState::Hunting)]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended.len(), 1);
}

#[test]
fn a_single_bar_sighting_mid_match_does_not_start_a_hunt() {
    let mut h = Harness::new();
    let flash = Arc::new(AtomicBool::new(false));
    let flashing = Arc::clone(&flash);
    h.deps.bar = Box::new(move |frame| flashing.swap(false, Ordering::SeqCst) || frame == Screen::Loading);
    h.run(|c| {
        let reads_at_start = counter();
        let (store, check) = (Arc::clone(&reads_at_start), reads_at_start);
        let (read1, read2) = (c.recognized(), c.recognized());
        let mut s = c.play_intro();
        s.extend([
            Step::act(move || store.store(read1(), Ordering::SeqCst)),
            Step::act(move || flash.store(true, Ordering::SeqCst)),
            Step::sleep(60),
            c.assert_state(MachineState::MatchActive),
            Step::act(move || assert_eq!(read2(), check.load(Ordering::SeqCst))),
        ]);
        s
    });
}

#[test]
fn run_survives_an_error_from_a_dependency_on_one_tick_and_keeps_operating() {
    let mut h = Harness::new();
    let captures = counter();
    h.deps.capture = Box::new(move |screen| {
        if bump(&captures) == 1 {
            return Err(CaptureError::Capture("boom: transient capture failure".into()).into());
        }
        Ok(Some(screen))
    });
    h.run(|c| {
        let life = c.life.clone();
        let mut s = c.play_intro();
        s.extend([
            c.assert_state(MachineState::MatchActive),
            Step::act(move || assert!(life.is_running())),
        ]);
        s
    });
}

#[test]
fn a_phantom_cycle_never_fires_on_match_ended() {
    let mut h = Harness::new();
    h.timings.hunt_ocr_window = ms(20);
    let world = h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            c.screen(Screen::Gameplay),
            c.wait_state(MachineState::MatchActive),
            c.screen(Screen::End),
            // The match-ended transition itself still happens.
            c.wait_state(MachineState::Idle),
        ]
    });
    let w = calls(&world);
    assert_eq!(w.calls.map_detected, Vec::<String>::new());
    assert_eq!(
        w.calls.match_ended,
        Vec::<String>::new(),
        "no detector map was showing, so nothing may be cleared"
    );
}

#[test]
fn the_missed_endgame_escape_also_skips_on_match_ended_when_no_map_was_confirmed() {
    let mut h = Harness::new();
    h.timings.hunt_ocr_window = ms(20);
    let world = h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
            c.screen(Screen::Gameplay),
            c.wait_state(MachineState::MatchActive),
            Step::sleep(20),
            c.screen(Screen::Loading),
            c.wait_state(MachineState::Hunting),
        ]
    });
    assert_eq!(calls(&world).calls.match_ended, Vec::<String>::new());
}

#[test]
fn release_overlay_makes_a_confirmed_detection_survive_the_match_ending() {
    let world = Harness::new().run(|c| {
        let (world, handle) = (Arc::clone(&c.world), c.handle.clone());
        let mut s = c.play_intro();
        s.extend([
            Step::act(move || assert_eq!(world.lock().unwrap().calls.map_detected, ["Blood Lodge"])),
            Step::act(move || handle.release_overlay()),
            c.screen(Screen::End),
            c.wait_state(MachineState::Idle),
        ]);
        s
    });
    assert_eq!(
        calls(&world).calls.match_ended,
        Vec::<String>::new(),
        "the user's manual pick must survive"
    );
}

#[test]
fn detect_in_customs_off_skips_a_custom_lobby_entirely() {
    let mut h = Harness::new();
    h.deps.custom = Box::new(|| true);
    h.deps.detect_in_customs = Box::new(|| false);
    let world = h.run(|c| {
        vec![
            // IDLE classifies the lobby as custom.
            Step::sleep(20),
            c.screen(Screen::Loading),
            Step::sleep(30),
            c.screen(Screen::Intro),
            Step::sleep(30),
            c.screen(Screen::End),
            Step::sleep(30),
        ]
    });
    let w = calls(&world);
    assert_eq!(w.calls.recognize, 0);
    assert_eq!(w.calls.map_detected, Vec::<String>::new());
    assert_eq!(w.calls.match_ended, Vec::<String>::new());
}

#[test]
fn idle_skips_the_roster_ocr_when_detection_in_customs_is_on() {
    let mut h = Harness::new();
    let lobby_reads = counter();
    let reads = Arc::clone(&lobby_reads);
    h.deps.custom = Box::new(move || {
        bump(&reads);
        true
    });
    h.run(|_| vec![Step::sleep(60)]);
    assert_eq!(lobby_reads.load(Ordering::SeqCst), 0);
}

#[test]
fn idle_still_classifies_the_lobby_when_detection_in_customs_is_off() {
    let mut h = Harness::new();
    let lobby_reads = counter();
    let reads = Arc::clone(&lobby_reads);
    h.deps.custom = Box::new(move || {
        bump(&reads);
        false
    });
    h.deps.detect_in_customs = Box::new(|| false);
    h.run(|_| vec![Step::sleep(60)]);
    assert!(lobby_reads.load(Ordering::SeqCst) > 0);
}

/// Upstream stops and restarts the machine while the confirming read is in
/// flight; here the read itself does it before returning its result.
#[test]
fn an_ocr_read_that_finishes_after_stop_never_reports_a_map_even_after_a_restart() {
    let mut h = Harness::new();
    h.timings.hunt_ocr_window = ms(10_000);
    let restarted: Arc<Mutex<Option<crate::clock::LoopToken>>> = Arc::default();
    let reads = counter();
    let (life, slot) = (h.life.clone(), Arc::clone(&restarted));
    h.deps.recognize = Box::new(move |_| match bump(&reads) {
        2 => {
            life.stop();
            *slot.lock().unwrap() = life.start();
            Some(MapMatch::new(None, "Blood Lodge"))
        }
        n if n > 2 => None,
        _ => Some(MapMatch::new(None, "Blood Lodge")),
    });

    let token = h.life.start().unwrap();
    let mut sm = DetectionStateMachine::new(h.deps, h.timings);
    let ctx = Ctx::new(&h.world, &h.life, sm.handle());
    h.clock.set_script([
        ctx.screen(Screen::Loading),
        ctx.wait_state(MachineState::Hunting),
        ctx.screen(Screen::Intro),
    ]);
    sm.run(&token, &*h.clock);
    assert!(h.clock.script_done());

    let token = restarted
        .lock()
        .unwrap()
        .take()
        .expect("the read restarted the machine");
    let life = h.life.clone();
    h.clock.set_script([Step::sleep(40), Step::act(move || life.stop())]);
    sm.run(&token, &*h.clock);
    assert_eq!(
        calls(&h.world).calls.map_detected,
        Vec::<String>::new(),
        "the stale loop must not fire on_map_detected"
    );
}

/// Upstream stops and restarts while the first loop is mid-capture; here the
/// capture does it. The stale loop must end after its capture.
#[test]
fn stop_and_start_leaves_exactly_one_loop_running() {
    let mut h = Harness::new();
    h.timings.idle_poll = ms(20);
    let captures = counter();
    let restarted: Arc<Mutex<Option<crate::clock::LoopToken>>> = Arc::default();
    let (life, slot, clock, count) = (
        h.life.clone(),
        Arc::clone(&restarted),
        Arc::clone(&h.clock),
        Arc::clone(&captures),
    );
    h.deps.capture = Box::new(move |_| {
        if bump(&count) == 1 {
            life.stop();
            *slot.lock().unwrap() = life.start();
        }
        clock.advance(ms(5));
        Ok(Some(Screen::Lobby))
    });

    let token = h.life.start().unwrap();
    let mut sm = DetectionStateMachine::new(h.deps, h.timings);
    sm.run(&token, &*h.clock);
    assert_eq!(
        captures.load(Ordering::SeqCst),
        1,
        "the stale loop must not capture again"
    );

    let token = restarted.lock().unwrap().take().unwrap();
    captures.store(0, Ordering::SeqCst);
    let life = h.life.clone();
    h.clock.set_script([Step::sleep(200), Step::act(move || life.stop())]);
    sm.run(&token, &*h.clock);
    // One loop: ~25 ms per tick, about 8 captures in 200 ms; two would double it.
    let n = captures.load(Ordering::SeqCst);
    assert!(n <= 10, "expected a single loop, saw {n} captures");
}

#[test]
fn end_of_match_detection_off_no_end_screen_ocr_and_the_map_stays() {
    let mut h = Harness::new();
    let endgame_calls = counter();
    let n = Arc::clone(&endgame_calls);
    h.deps.endgame = Box::new(move |_| {
        bump(&n);
        reading(true, true, "\"CONTINUE\" (1.00)")
    });
    h.deps.endgame_enabled = Box::new(|| false);
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([
            c.screen(Screen::End),
            Step::sleep(40),
            c.assert_state(MachineState::MatchActive),
        ]);
        s
    });
    let w = calls(&world);
    assert_eq!(w.calls.map_detected, ["Blood Lodge"]);
    assert_eq!(endgame_calls.load(Ordering::SeqCst), 0);
    assert_eq!(w.calls.match_ended, Vec::<String>::new());
}

#[test]
fn end_of_match_detection_off_a_loading_bar_mid_match_starts_a_hunt_but_keeps_the_map() {
    let mut h = Harness::new();
    h.deps.endgame_enabled = Box::new(|| false);
    let world = h.run(|c| {
        let mut s = c.play_intro();
        s.extend([c.screen(Screen::Loading), c.wait_state(MachineState::Hunting)]);
        s
    });
    assert_eq!(calls(&world).calls.match_ended, Vec::<String>::new());
}

#[test]
fn on_match_ended_reports_why_the_match_ended() {
    let world = Harness::new().run(|c| {
        let w = Arc::clone(&c.world);
        let mut s = c.play_intro();
        s.extend([
            c.screen(Screen::End),
            Step::wait_for("on_match_ended", move || {
                !w.lock().unwrap().calls.match_ended.is_empty()
            }),
        ]);
        s
    });
    assert!(calls(&world).calls.match_ended[0].contains("end screen confident read: \"CONTINUE\" (0.99)"));
}

// Beyond upstream: invariants the port relies on.

#[test]
fn a_missing_frame_does_not_break_the_bar_streak_in_idle() {
    let mut h = Harness::new();
    let captures = counter();
    // lobby (t0), bar (t5), no window (t10), bar (t15): still two consecutive
    // sightings, so the hunt starts at t15, not at t20 after a third one.
    h.deps.capture = Box::new(move |screen| Ok((bump(&captures) != 3).then_some(screen)));
    h.run(|c| {
        vec![
            c.screen(Screen::Loading),
            c.wait_state_within(MachineState::Hunting, 16),
        ]
    });
}

#[test]
fn run_leaves_the_machine_idle_once_stopped() {
    let h = Harness::new();
    let token = h.life.start().unwrap();
    let mut sm = DetectionStateMachine::new(h.deps, h.timings);
    let ctx = Ctx::new(&h.world, &h.life, sm.handle());
    h.clock.set_script(ctx.play_intro().into_iter().chain([Step::act({
        let life = h.life.clone();
        move || life.stop()
    })]));
    sm.run(&token, &*h.clock);
    assert_eq!(sm.state(), MachineState::Idle);
    assert_eq!(sm.handle().state(), MachineState::Idle);
}
