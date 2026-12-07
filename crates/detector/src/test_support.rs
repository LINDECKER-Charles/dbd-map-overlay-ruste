//! Virtual time for deterministic loop tests.
//!
//! The loop under test runs on the test thread; its only yield points are
//! [`Clock::sleep`] calls, which advance virtual time and play the scripted
//! test body ([`Step`]s) that falls inside the slept interval. This mirrors the
//! upstream Node tests, where the test body only ever ran while the machine
//! awaited a timer.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::clock::{Clock, LoopToken};

/// Upstream clone (read-only), `DBD_UPSTREAM_DIR` or a sibling of the workspace.
pub(crate) fn upstream_dir() -> PathBuf {
    std::env::var_os("DBD_UPSTREAM_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../dbd-map-overlay-upstream"),
        PathBuf::from,
    )
}

pub(crate) const fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

type Action = Box<dyn FnOnce() + Send>;
type Condition = Box<dyn FnMut() -> bool + Send>;

/// One instruction of a scripted test body.
pub(crate) enum Step {
    /// Runs immediately.
    Do(Action),
    /// `await sleep(ms)`.
    Sleep(Duration),
    /// `assert.ok(await waitFor(cond, timeout))`: panics on timeout.
    WaitFor(&'static str, Condition, Duration),
}

impl Step {
    pub(crate) fn act(f: impl FnOnce() + Send + 'static) -> Self {
        Self::Do(Box::new(f))
    }

    pub(crate) fn sleep(v: u64) -> Self {
        Self::Sleep(ms(v))
    }

    /// Waits with the upstream default timeout (500 ms).
    pub(crate) fn wait_for(what: &'static str, cond: impl FnMut() -> bool + Send + 'static) -> Self {
        Self::wait_for_within(what, 500, cond)
    }

    pub(crate) fn wait_for_within(
        what: &'static str,
        timeout: u64,
        cond: impl FnMut() -> bool + Send + 'static,
    ) -> Self {
        Self::WaitFor(what, Box::new(cond), ms(timeout))
    }
}

#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    step_started: Duration,
}

/// Virtual clock playing a [`Step`] script while the loop under test sleeps.
#[derive(Default)]
pub(crate) struct FakeClock {
    now: Mutex<Duration>,
    script: Mutex<Script>,
}

/// Virtual time after which a test is considered runaway.
const RUNAWAY: Duration = Duration::from_secs(600);

impl FakeClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn set_script(&self, steps: impl IntoIterator<Item = Step>) {
        let now = self.now();
        *self.script.lock().unwrap() = Script {
            steps: steps.into_iter().collect(),
            step_started: now,
        };
    }

    pub(crate) fn script_done(&self) -> bool {
        self.script.lock().unwrap().steps.is_empty()
    }

    /// Advances virtual time by `by`, playing the script steps that fall due.
    /// Steps run without any lock held, so they may call back into the clock.
    pub(crate) fn advance(&self, by: Duration) {
        let target = self.now() + by;
        assert!(target < RUNAWAY, "virtual time ran away: the script never completed");
        loop {
            let (step, started) = {
                let mut script = self.script.lock().unwrap();
                let Some(step) = script.steps.pop_front() else { break };
                (step, script.step_started)
            };
            let done_at = match step {
                Step::Do(action) => {
                    action();
                    self.now()
                }
                Step::Sleep(d) if started + d <= target => started + d,
                Step::WaitFor(what, mut cond, timeout) => {
                    if cond() {
                        self.now()
                    } else {
                        assert!(started + timeout > target, "timed out waiting for {what}");
                        self.requeue(Step::WaitFor(what, cond, timeout));
                        break;
                    }
                }
                pending @ Step::Sleep(_) => {
                    self.requeue(pending);
                    break;
                }
            };
            *self.now.lock().unwrap() = done_at;
            self.script.lock().unwrap().step_started = done_at;
        }
        let mut now = self.now.lock().unwrap();
        *now = (*now).max(target);
    }

    fn requeue(&self, step: Step) {
        self.script.lock().unwrap().steps.push_front(step);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    /// Like the real clock, a stale token does not sleep at all.
    fn sleep(&self, duration: Duration, token: &LoopToken) {
        if token.is_live() {
            self.advance(duration);
        }
    }
}
