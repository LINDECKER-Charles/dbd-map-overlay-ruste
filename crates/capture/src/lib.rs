//! Game window capture. See `docs/upstream/detection.md` §2.

use std::time::Instant;

use dbd_detector::{CaptureError, FrameSource, RgbaFrame};
use xcap::Window;

/// Title substrings identifying the Dead by Daylight window (lowercase).
const DBD_TITLE_PATTERNS: [&str; 2] = ["deadbydaylight", "dead by daylight"];

/// Case-insensitive title filter: a window matches when its title contains any pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleMatcher {
    patterns: Vec<String>,
}

impl TitleMatcher {
    /// Matches `deadbydaylight` / `dead by daylight`, like upstream `isDbdTitle`.
    pub fn dead_by_daylight() -> Self {
        Self::containing(DBD_TITLE_PATTERNS)
    }

    /// Matches titles containing any of `patterns`, ignoring case.
    pub fn containing<I, S>(patterns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self {
            patterns: patterns.into_iter().map(|p| p.as_ref().to_lowercase()).collect(),
        }
    }

    pub fn matches(&self, title: &str) -> bool {
        let title = title.to_lowercase();
        self.patterns.iter().any(|p| title.contains(p))
    }
}

/// Outcome last reported to the log; a line is emitted only when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogState {
    Missing,
    Error,
    Ok { width: u32, height: u32 },
}

/// Remembers the last [`LogState`] so steady states are logged once.
#[derive(Debug, Default)]
struct LogDedup(Option<LogState>);

impl LogDedup {
    /// Records `state`; returns `true` when it differs from the previous one.
    fn changed(&mut self, state: LogState) -> bool {
        let changed = self.0 != Some(state);
        self.0 = Some(state);
        changed
    }
}

/// Captures the Dead by Daylight window (not a monitor) as RGBA frames, via `xcap`.
///
/// The first window whose title matches (OS enumeration order) is cached and reused
/// while its title still matches and it is not minimised. A failed capture drops the
/// cache and yields `Ok(None)` for that tick; the next call re-enumerates.
///
/// Minimised windows are skipped: Windows reports a stale or empty surface for them.
///
/// # Exclusive fullscreen
///
/// The window is captured through the OS compositor (GDI / Windows Graphics Capture).
/// A game in *exclusive* fullscreen bypasses it, so the frame may come back black or
/// frozen. Borderless / windowed fullscreen is required for reliable capture.
///
/// # Cost
///
/// `RgbaFrame` stores an `Arc<[u8]>`, so the pixel buffer is copied once when the
/// `xcap` image is converted.
#[derive(Debug)]
pub struct GameWindowCapture {
    matcher: TitleMatcher,
    window: Option<Window>,
    log: LogDedup,
}

impl Default for GameWindowCapture {
    fn default() -> Self {
        Self::new(TitleMatcher::dead_by_daylight())
    }
}

impl GameWindowCapture {
    pub fn new(matcher: TitleMatcher) -> Self {
        Self {
            matcher,
            window: None,
            log: LogDedup::default(),
        }
    }

    /// Returns the cached window if still valid, otherwise enumerates and caches the first match.
    fn resolve_window(&mut self) -> Result<Option<(Window, String)>, CaptureError> {
        if let Some(window) = self.window.take()
            && let Ok(title) = window.title()
            && self.matcher.matches(&title)
            && !window.is_minimized().unwrap_or(true)
        {
            self.window = Some(window.clone());
            return Ok(Some((window, title)));
        }

        let windows = Window::all().map_err(|e| CaptureError::Capture(format!("window enumeration failed: {e}")))?;
        let found = windows.iter().find_map(|w| {
            let title = w.title().ok()?;
            (self.matcher.matches(&title) && !w.is_minimized().unwrap_or(true)).then(|| (w.clone(), title))
        });
        if let Some((window, _)) = &found {
            self.window = Some(window.clone());
        } else if self.log.changed(LogState::Missing) {
            tracing::warn!(
                "DBD window not found among {} window(s): {}",
                windows.len(),
                describe_titles(&windows)
            );
        }
        Ok(found)
    }

    fn grab(&mut self, window: &Window, title: &str) -> Result<RgbaFrame, String> {
        let started = Instant::now();
        let image = window.capture_image().map_err(|e| e.to_string())?;
        let (width, height) = image.dimensions();
        let frame = RgbaFrame::new(width, height, image.into_raw())
            .ok_or_else(|| format!("unusable {width}x{height} capture"))?;
        if self.log.changed(LogState::Ok { width, height }) {
            tracing::info!(
                "capturing DBD window \"{title}\" ({width}x{height}), first capture took {} ms",
                started.elapsed().as_millis()
            );
        }
        Ok(frame)
    }
}

fn describe_titles(windows: &[Window]) -> String {
    windows
        .iter()
        .map(|w| match w.title() {
            Ok(t) if t.is_empty() => "[untitled]".to_owned(),
            Ok(t) => t,
            Err(_) => "[unknown]".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl FrameSource for GameWindowCapture {
    fn capture(&mut self) -> Result<Option<RgbaFrame>, CaptureError> {
        let Some((window, title)) = self.resolve_window()? else {
            return Ok(None);
        };
        match self.grab(&window, &title) {
            Ok(frame) => Ok(Some(frame)),
            Err(message) => {
                self.window = None;
                if self.log.changed(LogState::Error) {
                    tracing::warn!("DBD window capture failed ({message})");
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbd_matcher_accepts_known_titles_case_insensitively() {
        let m = TitleMatcher::dead_by_daylight();
        for title in [
            "DeadByDaylight",
            "DeadByDaylight  ",
            "Dead By Daylight",
            "DEAD BY DAYLIGHT - Steam",
            "xdeadbydaylightx",
        ] {
            assert!(m.matches(title), "{title}");
        }
    }

    #[test]
    fn dbd_matcher_rejects_other_windows() {
        let m = TitleMatcher::dead_by_daylight();
        for title in [
            "",
            "DBD Map Overlay",
            "DBD Map Overlay for OBS",
            "Dead by",
            "Daylight",
            "dead  by daylight",
        ] {
            assert!(!m.matches(title), "{title}");
        }
    }

    #[test]
    fn custom_matcher_is_case_insensitive_and_any_of() {
        let m = TitleMatcher::containing(["Explorer", "Chrome"]);
        assert!(m.matches("File EXPLORER"));
        assert!(m.matches("google chrome"));
        assert!(!m.matches("notepad"));
    }

    #[test]
    fn log_dedup_reports_only_state_changes() {
        let mut d = LogDedup::default();
        let ok = LogState::Ok {
            width: 1920,
            height: 1080,
        };
        assert!(d.changed(LogState::Missing));
        assert!(!d.changed(LogState::Missing));
        assert!(d.changed(ok));
        assert!(!d.changed(ok));
        assert!(d.changed(LogState::Ok {
            width: 1280,
            height: 720
        }));
        assert!(d.changed(LogState::Error));
        assert!(d.changed(LogState::Missing));
    }
}
