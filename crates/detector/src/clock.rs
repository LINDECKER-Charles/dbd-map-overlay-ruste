//! Time and cancellation for the detection loops.
//!
//! Loops never read the wall clock or sleep directly: they go through a
//! [`Clock`], so tests drive them on virtual time. Cancellation follows the
//! upstream generation scheme: [`Lifecycle::stop`] bumps a generation, every
//! [`LoopToken`] minted before it turns stale, and a stale loop neither reports
//! nor keeps running once its current blocking call returns.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Monotonic time source and sleeper.
pub trait Clock: Send + Sync {
    /// Time elapsed since an arbitrary, fixed origin.
    fn now(&self) -> Duration;

    /// Waits for `duration`, returning early as soon as `token` goes stale.
    fn sleep(&self, duration: Duration, token: &LoopToken);
}

/// The real clock: [`Instant`]-based, sleeps interruptible by [`Lifecycle::stop`].
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { origin: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep(&self, duration: Duration, token: &LoopToken) {
        token.wait(duration);
    }
}

#[derive(Debug, Default)]
struct Generation {
    running: bool,
    value: u64,
}

#[derive(Debug, Default)]
struct Shared {
    generation: Mutex<Generation>,
    stopped: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Generation> {
        self.generation.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Start/stop state of one detector, shared with the loops it spawned.
#[derive(Debug, Clone, Default)]
pub struct Lifecycle {
    shared: Arc<Shared>,
}

impl Lifecycle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the detector running and returns the token of the new generation,
    /// or `None` when it already runs (upstream `start()` is idempotent).
    pub fn start(&self) -> Option<LoopToken> {
        let mut g = self.shared.lock();
        if g.running {
            return None;
        }
        g.running = true;
        g.value += 1;
        Some(LoopToken {
            shared: Arc::clone(&self.shared),
            generation: g.value,
        })
    }

    /// Stops the detector: every token turns stale and sleeping loops wake up.
    /// Waits for a [`LoopToken::run_if_live`] section in progress, so nothing
    /// is reported by a stale loop once this returns.
    pub fn stop(&self) {
        let mut g = self.shared.lock();
        g.running = false;
        g.value += 1;
        drop(g);
        self.shared.stopped.notify_all();
    }

    pub fn is_running(&self) -> bool {
        self.shared.lock().running
    }

    /// Token of the current generation while running.
    pub fn token(&self) -> Option<LoopToken> {
        let g = self.shared.lock();
        g.running.then(|| LoopToken {
            shared: Arc::clone(&self.shared),
            generation: g.value,
        })
    }
}

/// Proof that a loop belongs to a given generation of a [`Lifecycle`].
#[derive(Debug, Clone)]
pub struct LoopToken {
    shared: Arc<Shared>,
    generation: u64,
}

impl LoopToken {
    /// Whether the owning detector still runs this generation.
    pub fn is_live(&self) -> bool {
        Self::live_in(&self.shared.lock(), self.generation)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Runs `f` only while live, holding off [`Lifecycle::stop`] until it returns.
    /// `f` must not start or stop the same lifecycle (it would deadlock).
    pub fn run_if_live<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let g = self.shared.lock();
        Self::live_in(&g, self.generation).then(f)
    }

    /// Blocks for `duration` or until the token goes stale.
    pub fn wait(&self, duration: Duration) {
        let g = self.shared.lock();
        let _unused = self
            .shared
            .stopped
            .wait_timeout_while(g, duration, |g| Self::live_in(g, self.generation))
            .unwrap_or_else(PoisonError::into_inner);
    }

    fn live_in(g: &Generation, generation: u64) -> bool {
        g.running && g.value == generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_is_idempotent_and_stop_invalidates_tokens() {
        let life = Lifecycle::new();
        let first = life.start().unwrap();
        assert!(life.start().is_none());
        assert!(first.is_live());
        life.stop();
        assert!(!first.is_live());
        let second = life.start().unwrap();
        assert!(!first.is_live(), "a restart must not revive an old token");
        assert!(second.is_live());
        assert_eq!(life.token().unwrap().generation(), second.generation());
    }

    #[test]
    fn stop_wakes_a_sleeping_loop() {
        let life = Lifecycle::new();
        let token = life.start().unwrap();
        let clock = SystemClock::new();
        let sleeper = std::thread::spawn(move || {
            let t0 = Instant::now();
            clock.sleep(Duration::from_secs(30), &token);
            t0.elapsed()
        });
        std::thread::sleep(Duration::from_millis(20));
        life.stop();
        assert!(sleeper.join().unwrap() < Duration::from_secs(5));
    }

    #[test]
    fn stale_tokens_skip_guarded_sections() {
        let life = Lifecycle::new();
        let token = life.start().unwrap();
        assert_eq!(token.run_if_live(|| 1), Some(1));
        life.stop();
        assert_eq!(token.run_if_live(|| 1), None);
    }
}
