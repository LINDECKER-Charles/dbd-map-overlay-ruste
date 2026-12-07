//! Keybind mode: no background loop; a hotkey press starts a short burst of
//! map-title reads that stops at the first match (upstream `keybind-detector.js`).
//!
//! The first match wins, unlike the two-read confirmation of the automatic
//! hunt: the user asked for this read and fixes a wrong pick by pressing
//! again. A press during a burst pushes its deadline out instead of starting
//! a second one.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::clock::{Clock, Lifecycle, LoopToken};
use crate::error::DetectorError;
use crate::events::{KeybindStatus, REASON_NO_TITLE, REASON_NO_WINDOW};
use crate::ocr_matcher::MapMatch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeybindTimings {
    /// Between reads.
    pub poll: Duration,
    /// Length of a burst, from the last press.
    pub burst: Duration,
}

impl KeybindTimings {
    pub const PRODUCTION: Self = Self {
        poll: Duration::from_millis(400),
        burst: Duration::from_secs(8),
    };
}

impl Default for KeybindTimings {
    fn default() -> Self {
        Self::PRODUCTION
    }
}

/// What a burst needs from the world.
pub trait BurstDeps {
    type Frame;

    /// `Ok(None)` when the game window is not there: the burst gives up.
    fn capture_frame(&mut self) -> Result<Option<Self::Frame>, DetectorError>;
    fn recognize_map_text(&mut self, frame: &Self::Frame) -> Result<Option<MapMatch>, DetectorError>;
    fn on_map_detected(&mut self, key: &str);
    fn on_status(&mut self, status: KeybindStatus);
    /// A read failed; the burst goes on.
    fn on_error(&mut self, error: &DetectorError);
}

#[derive(Debug, Default)]
struct Slot {
    deadline: Duration,
    /// Generation of the burst in progress.
    active: Option<u64>,
}

/// Hotkey-driven detector. [`KeybindDetector::trigger`] hands back the burst to
/// run, so the caller decides where it runs (a thread in production).
#[derive(Clone)]
pub struct KeybindDetector {
    lifecycle: Lifecycle,
    clock: Arc<dyn Clock>,
    timings: KeybindTimings,
    slot: Arc<Mutex<Slot>>,
}

impl std::fmt::Debug for KeybindDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeybindDetector")
            .field("lifecycle", &self.lifecycle)
            .field("timings", &self.timings)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

impl KeybindDetector {
    pub fn new(lifecycle: Lifecycle, clock: Arc<dyn Clock>, timings: KeybindTimings) -> Self {
        Self {
            lifecycle,
            clock,
            timings,
            slot: Arc::default(),
        }
    }

    /// Arms the hotkey. Idempotent.
    pub fn start(&self) {
        self.lifecycle.start();
    }

    /// Disarms the hotkey; a burst in progress reports nothing more.
    pub fn stop(&self) {
        self.lifecycle.stop();
        self.lock().active = None;
    }

    /// Whether a burst is reading right now.
    pub fn scanning(&self) -> bool {
        self.lock().active.is_some()
    }

    /// Hotkey press. Returns the burst to run, or `None` when stopped or when
    /// the press only extended the burst in progress.
    #[must_use = "the returned burst does nothing until run"]
    pub fn trigger(&self) -> Option<KeybindBurst> {
        let Some(token) = self.lifecycle.token() else {
            tracing::info!("detect-map key pressed but keybind detection is not running, ignored");
            return None;
        };
        let mut slot = self.lock();
        slot.deadline = self.clock.now() + self.timings.burst;
        if slot.active.is_some() {
            tracing::info!(
                "detect-map key pressed again, burst extended by {:?}",
                self.timings.burst
            );
            return None;
        }
        slot.active = Some(token.generation());
        Some(KeybindBurst {
            token,
            clock: Arc::clone(&self.clock),
            poll: self.timings.poll,
            slot: Arc::clone(&self.slot),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One burst of reads, from [`KeybindDetector::trigger`].
pub struct KeybindBurst {
    token: LoopToken,
    clock: Arc<dyn Clock>,
    poll: Duration,
    slot: Arc<Mutex<Slot>>,
}

impl std::fmt::Debug for KeybindBurst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeybindBurst")
            .field("token", &self.token)
            .field("poll", &self.poll)
            .finish_non_exhaustive()
    }
}

impl KeybindBurst {
    /// Generation the burst belongs to: stale once the detector is stopped.
    pub fn token(&self) -> &LoopToken {
        &self.token
    }

    /// Reads every `poll` until a map is found, the window is missing or the
    /// deadline passes (checked before each read only, so the last read may
    /// overrun it). Reports nothing once the detector was stopped.
    pub fn run<D: BurstDeps>(self, deps: &mut D) {
        let started_at = self.clock.now();
        // Counts frames seen: zero means the game window never showed up.
        let mut reads = 0_u32;
        tracing::info!("burst started (OCR every {:?})", self.poll);
        deps.on_status(KeybindStatus::Scanning);

        while self.token.is_live() && self.clock.now() < self.deadline() {
            match self.read(deps, &mut reads) {
                Ok(Read::Matched(result)) => {
                    let key = result.detection_key();
                    tracing::info!(
                        "burst matched {key:?} after {:?}, {reads} read(s)",
                        self.clock.now().saturating_sub(started_at)
                    );
                    deps.on_map_detected(&key);
                    deps.on_status(KeybindStatus::Matched { key, reads });
                    return;
                }
                Ok(Read::Stale) => return,
                // No game window: retrying for the whole burst will not make one appear.
                Ok(Read::NoWindow) => break,
                Ok(Read::Nothing) => {}
                Err(err) => {
                    if !self.token.is_live() {
                        return;
                    }
                    tracing::warn!("burst read failed, continuing: {err}");
                    deps.on_error(&err);
                }
            }
            self.clock.sleep(self.poll, &self.token);
        }

        if !self.token.is_live() {
            return;
        }
        let reason = if reads > 0 { REASON_NO_TITLE } else { REASON_NO_WINDOW };
        tracing::info!(
            "burst ended after {:?}, {reads} read(s): {reason}",
            self.clock.now().saturating_sub(started_at)
        );
        deps.on_status(KeybindStatus::NotFound {
            reason: reason.to_owned(),
            reads: Some(reads),
        });
    }

    fn read<D: BurstDeps>(&self, deps: &mut D, reads: &mut u32) -> Result<Read, DetectorError> {
        let frame = deps.capture_frame()?;
        if !self.token.is_live() {
            return Ok(Read::Stale);
        }
        let Some(frame) = frame else {
            return Ok(Read::NoWindow);
        };
        *reads += 1;
        let result = deps.recognize_map_text(&frame)?;
        if !self.token.is_live() {
            return Ok(Read::Stale);
        }
        Ok(result.map_or(Read::Nothing, Read::Matched))
    }

    fn deadline(&self) -> Duration {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).deadline
    }
}

impl Drop for KeybindBurst {
    /// Frees the slot unless the detector was stopped (and maybe re-armed) meanwhile.
    fn drop(&mut self) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.active == Some(self.token.generation()) {
            slot.active = None;
        }
    }
}

enum Read {
    Matched(MapMatch),
    Nothing,
    NoWindow,
    Stale,
}

#[cfg(test)]
mod tests;
