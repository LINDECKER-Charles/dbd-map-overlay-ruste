//! Automatic mode loop: `IDLE` → `HUNTING` → `MATCH_ACTIVE` (upstream
//! `detection-state-machine.js`, `docs/upstream/detection.md` §6).
//!
//! IDLE stays cheap (one pixel check per tick). Two consecutive loading-bar
//! sightings start a hunt, which OCRs the map title only once the bar is gone
//! (the title prints in the intro, never on the loading screen) and confirms
//! it on two identical reads. `MATCH_ACTIVE` watches for the end of the match.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use crate::clock::{Clock, LoopToken};
use crate::endgame::EndgameReading;
use crate::error::DetectorError;
use crate::ocr_matcher::MapMatch;

const HEARTBEAT: Duration = Duration::from_secs(2);

/// Polling cadence and limits of the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    pub idle_poll: Duration,
    /// Between OCR reads while hunting.
    pub hunt_poll: Duration,
    /// Between bar checks while the loading bar is still up (no OCR then).
    pub hunt_bar_poll: Duration,
    /// Replaces `hunt_poll` after a hunt that found no map, until one confirms.
    pub hunt_backoff_poll: Duration,
    /// OCR runs this long after the bar was last seen.
    pub hunt_ocr_window: Duration,
    /// Caps a whole hunt: public loading screens wait for every player.
    pub hunt_timeout: Duration,
    pub match_poll: Duration,
    /// Consecutive bar sightings needed to start a hunt.
    pub bar_confirm_ticks: u32,
}

impl Timings {
    pub const PRODUCTION: Self = Self {
        idle_poll: Duration::from_millis(1500),
        hunt_poll: Duration::from_millis(350),
        hunt_bar_poll: Duration::from_millis(1000),
        hunt_backoff_poll: Duration::from_millis(1000),
        hunt_ocr_window: Duration::from_secs(20),
        hunt_timeout: Duration::from_secs(120),
        match_poll: Duration::from_millis(2500),
        bar_confirm_ticks: 2,
    };
}

impl Default for Timings {
    fn default() -> Self {
        Self::PRODUCTION
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MachineState {
    Idle,
    Hunting,
    MatchActive,
}

impl MachineState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hunting,
            2 => Self::MatchActive,
            _ => Self::Idle,
        }
    }
}

/// What the loop needs from the world. `Frame` is opaque to the machine.
pub trait MachineDeps {
    type Frame;

    /// `Ok(None)` when the game window is not there.
    fn capture_frame(&mut self) -> Result<Option<Self::Frame>, DetectorError>;
    fn has_filled_progress_bar(&mut self, frame: &Self::Frame) -> Result<bool, DetectorError>;
    fn is_custom_lobby(&mut self, frame: &Self::Frame) -> Result<bool, DetectorError>;
    fn recognize_map_text(&mut self, frame: &Self::Frame) -> Result<Option<MapMatch>, DetectorError>;
    fn detect_endgame(&mut self, frame: &Self::Frame) -> Result<EndgameReading, DetectorError>;
    /// A map confirmed by two identical reads; `key` is `Realm/Map` or `Map`.
    fn on_map_detected(&mut self, key: &str);
    /// The match the detector put a map up for is over.
    fn on_match_ended(&mut self, reason: &str);
    /// Read every tick: `false` skips map detection in custom lobbies.
    fn detect_in_customs(&mut self) -> bool;
    /// Read every tick: end-of-match detection is opt-in.
    fn endgame_enabled(&mut self) -> bool;
}

#[derive(Debug, Default)]
struct Shared {
    state: AtomicU8,
    detector_owns_overlay: AtomicBool,
}

/// Thread-safe view of a running machine.
#[derive(Debug, Clone)]
pub struct MachineHandle(Arc<Shared>);

impl MachineHandle {
    pub fn state(&self) -> MachineState {
        MachineState::from_u8(self.0.state.load(Ordering::Acquire))
    }

    /// The user picked or hid a map: the end of the match must not clear it.
    pub fn release_overlay(&self) {
        self.0.detector_owns_overlay.store(false, Ordering::Release);
    }
}

/// The automatic detection loop. Run it with [`DetectionStateMachine::run`].
#[derive(Debug)]
#[expect(clippy::struct_excessive_bools, reason = "independent upstream flags")]
pub struct DetectionStateMachine<D> {
    deps: D,
    timings: Timings,
    shared: Arc<Shared>,
    state: MachineState,
    /// Cached from IDLE: the lobby is usually gone once HUNTING starts.
    last_lobby_was_custom: bool,
    /// Real gameplay seen since the hunt: a bar now means a new loading screen,
    /// not the tail of the one we came from.
    match_seen_bright: bool,
    /// One low-confidence endgame read is a candidate; two in a row end the match.
    endgame_seen: bool,
    bar_sightings: u32,
    last_hunt_failed: bool,
    /// Custom match with detection in customs off: only wait for the next loading screen.
    skip_match_active: bool,
}

impl<D: MachineDeps> DetectionStateMachine<D> {
    pub fn new(deps: D, timings: Timings) -> Self {
        Self {
            deps,
            timings,
            shared: Arc::default(),
            state: MachineState::Idle,
            last_lobby_was_custom: false,
            match_seen_bright: false,
            endgame_seen: false,
            bar_sightings: 0,
            last_hunt_failed: false,
            skip_match_active: false,
        }
    }

    pub fn handle(&self) -> MachineHandle {
        MachineHandle(Arc::clone(&self.shared))
    }

    pub fn state(&self) -> MachineState {
        self.state
    }

    /// Runs until `token` goes stale. A failed step is logged and retried after
    /// `idle_poll`; a step that returns after the token went stale reports
    /// nothing. Leaves the machine IDLE, as upstream `stop()`.
    pub fn run(&mut self, token: &LoopToken, clock: &dyn Clock) {
        while token.is_live() {
            let tick = match self.state {
                MachineState::Idle => self.tick_idle(token, clock),
                MachineState::Hunting => self.run_hunting(token, clock),
                MachineState::MatchActive => self.run_match_active(token, clock),
            };
            if let Err(err) = tick {
                if !token.is_live() {
                    break;
                }
                tracing::warn!("detection tick failed, continuing: {err}");
                clock.sleep(self.timings.idle_poll, token);
            }
        }
        self.set_state(MachineState::Idle);
        self.bar_sightings = 0;
    }

    fn set_state(&mut self, state: MachineState) {
        self.state = state;
        self.shared.state.store(state as u8, Ordering::Release);
    }

    fn set_owns_overlay(&self, owns: bool) {
        self.shared.detector_owns_overlay.store(owns, Ordering::Release);
    }

    /// Whether this sighting completes the streak that starts a hunt.
    fn confirm_bar(&mut self) -> bool {
        self.bar_sightings += 1;
        if self.bar_sightings < self.timings.bar_confirm_ticks {
            return false;
        }
        self.bar_sightings = 0;
        true
    }

    fn tick_idle(&mut self, token: &LoopToken, clock: &dyn Clock) -> Result<(), DetectorError> {
        let frame = self.deps.capture_frame()?;
        if let Some(frame) = frame.filter(|_| token.is_live()) {
            if self.deps.has_filled_progress_bar(&frame)? {
                if !token.is_live() {
                    return Ok(());
                }
                if self.confirm_bar() {
                    tracing::info!("IDLE -> HUNTING (loading screen detected)");
                    self.set_state(MachineState::Hunting);
                    return Ok(());
                }
                clock.sleep(self.timings.idle_poll, token);
                return Ok(());
            }
            // A missing frame does not break the streak; a frame without a bar does.
            self.bar_sightings = 0;
            if self.deps.detect_in_customs() {
                self.last_lobby_was_custom = false;
            } else {
                let custom = self.deps.is_custom_lobby(&frame)?;
                if token.is_live() {
                    self.last_lobby_was_custom = custom;
                }
            }
        }
        clock.sleep(self.timings.idle_poll, token);
        Ok(())
    }

    fn run_hunting(&mut self, token: &LoopToken, clock: &dyn Clock) -> Result<(), DetectorError> {
        if self.last_lobby_was_custom && !self.deps.detect_in_customs() {
            tracing::info!("HUNTING -> MATCH_ACTIVE (custom lobby, detection in customs off: no map OCR)");
            self.set_state(MachineState::MatchActive);
            self.skip_match_active = true;
            return Ok(());
        }
        self.skip_match_active = false;

        let t = self.timings;
        let started_at = clock.now();
        let deadline = started_at + t.hunt_timeout;
        let ocr_poll = if self.last_hunt_failed {
            t.hunt_backoff_poll
        } else {
            t.hunt_poll
        };
        let mut last_bar_at = started_at;
        let mut ocr_reads = 0_u32;
        let mut pending_key: Option<String> = None;
        let mut last_heartbeat_at = started_at;
        tracing::info!(
            "HUNTING started (timeout {:?}, OCR window {:?} after the loading bar, OCR every {ocr_poll:?}{})",
            t.hunt_timeout,
            t.hunt_ocr_window,
            if self.last_hunt_failed {
                ", slowed down: the last hunt found no map"
            } else {
                ""
            }
        );

        while token.is_live()
            && self.state == MachineState::Hunting
            && clock.now() < deadline.min(last_bar_at + t.hunt_ocr_window)
        {
            let mut poll = ocr_poll;
            if let Some(frame) = self.deps.capture_frame()?.filter(|_| token.is_live()) {
                let loading = self.deps.has_filled_progress_bar(&frame)?;
                if !token.is_live() {
                    return Ok(());
                }
                if loading {
                    // No OCR while the bar is up; the OCR window restarts from here.
                    last_bar_at = clock.now();
                    pending_key = None;
                    poll = t.hunt_bar_poll;
                } else {
                    ocr_reads += 1;
                    let result = self.deps.recognize_map_text(&frame)?;
                    if !token.is_live() {
                        return Ok(());
                    }
                    // An empty read keeps the candidate: A, nothing, A confirms.
                    if let Some(result) = result {
                        let key = result.detection_key();
                        if pending_key.as_deref() == Some(key.as_str()) {
                            tracing::info!(
                                "HUNTING confirmed {key:?} after {:?} (2 matching reads) -> MATCH_ACTIVE",
                                clock.now().saturating_sub(started_at)
                            );
                            self.deps.on_map_detected(&key);
                            self.set_owns_overlay(true);
                            self.match_seen_bright = false;
                            self.endgame_seen = false;
                            self.last_hunt_failed = false;
                            self.set_state(MachineState::MatchActive);
                            return Ok(());
                        }
                        tracing::debug!("HUNTING candidate {key:?}, needs one more matching read");
                        pending_key = Some(key);
                    }
                }
            }
            let now = clock.now();
            if now.saturating_sub(last_heartbeat_at) >= HEARTBEAT {
                tracing::debug!(
                    "HUNTING for {:?}: {ocr_reads} OCR read(s), loading bar last seen {:?} ago",
                    now.saturating_sub(started_at),
                    now.saturating_sub(last_bar_at)
                );
                last_heartbeat_at = now;
            }
            clock.sleep(poll, token);
        }

        if token.is_live() && self.state == MachineState::Hunting {
            tracing::info!(
                "HUNTING ended after {:?} ({ocr_reads} OCR read(s)) without a map -> MATCH_ACTIVE anyway",
                clock.now().saturating_sub(started_at)
            );
            self.last_hunt_failed = true;
            self.match_seen_bright = false;
            self.endgame_seen = false;
            self.set_state(MachineState::MatchActive);
        }
        Ok(())
    }

    /// Only a map the detector confirmed itself may be cleared: a phantom cycle
    /// (false loading screen, hunt timeout, false end screen) must not wipe a
    /// map the user picked.
    fn end_match(&mut self, reason: &str) {
        if self.shared.detector_owns_overlay.swap(false, Ordering::AcqRel) {
            self.deps.on_match_ended(reason);
        }
    }

    fn run_match_active(&mut self, token: &LoopToken, clock: &dyn Clock) -> Result<(), DetectorError> {
        if self.skip_match_active {
            self.tick_idle(token, clock)?;
            if self.state == MachineState::Hunting {
                // Back through IDLE so the next lobby refreshes the custom flag.
                self.set_state(MachineState::Idle);
                // The bar path of tick_idle does not sleep.
                clock.sleep(self.timings.match_poll, token);
            }
            return Ok(());
        }

        let endgame_enabled = self.deps.endgame_enabled();
        if let Some(frame) = self.deps.capture_frame()?.filter(|_| token.is_live()) {
            let endgame = if endgame_enabled {
                self.deps.detect_endgame(&frame)?
            } else {
                EndgameReading::default()
            };
            if !token.is_live() {
                return Ok(());
            }
            if endgame.seen {
                if endgame.confident || self.endgame_seen {
                    let how = if endgame.confident {
                        "confident read"
                    } else {
                        "confirmed on 2 consecutive reads"
                    };
                    tracing::info!("MATCH_ACTIVE -> IDLE (end screen {how})");
                    let text = if endgame.text.is_empty() {
                        "?"
                    } else {
                        endgame.text.as_str()
                    };
                    self.end_match(&format!("end screen {how}: {text}"));
                    self.set_state(MachineState::Idle);
                    return Ok(());
                }
                tracing::debug!("MATCH_ACTIVE end screen candidate (low confidence), needs one more read");
                self.endgame_seen = true;
                clock.sleep(self.timings.match_poll, token);
                return Ok(());
            }
            self.endgame_seen = false;

            // A fresh loading screen also means the match ended (missed end screen).
            let loading = self.deps.has_filled_progress_bar(&frame)?;
            if !token.is_live() {
                return Ok(());
            }
            if loading {
                if self.match_seen_bright && self.confirm_bar() {
                    if endgame_enabled {
                        tracing::info!("MATCH_ACTIVE -> HUNTING (loading screen, the end screen was missed)");
                        self.end_match("loading bar seen during the match (missed end screen)");
                    } else {
                        tracing::info!(
                            "MATCH_ACTIVE -> HUNTING (loading screen; end-of-match detection off, overlay kept)"
                        );
                    }
                    self.set_state(MachineState::Hunting);
                    return Ok(());
                }
            } else {
                self.match_seen_bright = true;
                self.bar_sightings = 0;
            }
        }
        clock.sleep(self.timings.match_poll, token);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
