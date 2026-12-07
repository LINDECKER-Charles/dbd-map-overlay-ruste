//! Whether Dead by Daylight is running: a `DeadByDaylight*` process exists.
//! The overlay draws over the game only.
//!
//! The process, not the window: a minimised game (alt-tab out of exclusive
//! fullscreen) is still running, and a browser tab titled "Dead by Daylight"
//! is not the game.
//!
//! Fails open: if processes cannot be listed, or on any platform but Windows,
//! the game counts as running, so the overlay behaves as if this check did not
//! exist.

use tokio::sync::watch;

#[cfg(windows)]
const POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// Starts watching on its own thread. `false` until the first poll.
pub fn watch() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(!cfg!(windows));
    #[cfg(windows)]
    {
        let fallback = tx.clone();
        let started = std::thread::Builder::new()
            .name("game-watch".into())
            .spawn(move || poll(&tx));
        if let Err(e) = started {
            tracing::warn!(error = %e, "game: watcher not started, overlay always allowed");
            fallback.send_replace(true);
        }
    }
    rx
}

#[cfg(windows)]
fn poll(tx: &watch::Sender<bool>) {
    let mut failing = false;
    while !tx.is_closed() {
        let running = match crate::win32::any_process(is_game_executable) {
            Ok(running) => {
                failing = false;
                running
            }
            Err(e) => {
                if !std::mem::replace(&mut failing, true) {
                    tracing::warn!(error = %e, "game: cannot list processes, overlay allowed");
                }
                true
            }
        };
        if tx.send_if_modified(|v| std::mem::replace(v, running) != running) {
            tracing::info!(running, "game");
        }
        std::thread::sleep(POLL);
    }
}

/// `DeadByDaylight-Win64-Shipping.exe` (Steam, Epic Games),
/// `DeadByDaylight-WinGDK-Shipping.exe` (Microsoft Store) and the
/// `DeadByDaylight.exe` launcher.
#[cfg(any(windows, test))]
fn is_game_executable(name: &str) -> bool {
    const PREFIX: &str = "deadbydaylight";
    name.get(..PREFIX.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_game_executables() {
        for name in [
            "DeadByDaylight-Win64-Shipping.exe",
            "DeadByDaylight-WinGDK-Shipping.exe",
            "DeadByDaylight.exe",
            "deadbydaylight-win64-shipping.exe",
        ] {
            assert!(is_game_executable(name), "{name}");
        }
    }

    #[test]
    fn ignores_other_executables() {
        for name in [
            "",
            "dbd-map-overlay.exe",
            "start_protected_game.exe",
            "chrome.exe",
            "Dead by Daylight.exe",
            "DeadBy.exe",
            "éDeadByDaylight.exe",
        ] {
            assert!(!is_game_executable(name), "{name}");
        }
    }
}
