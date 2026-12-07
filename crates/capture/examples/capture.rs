//! Captures the DBD window (or any window with `--title=<substring>`) to a PNG.
//!
//! `cargo run -p dbd-capture --example capture -- [--title=<substring>] [--out=<file.png>]`

use std::{path::PathBuf, process::ExitCode, time::Instant};

use dbd_capture::{GameWindowCapture, TitleMatcher};
use dbd_detector::FrameSource;

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_env_filter("info").init();

    let mut title = None;
    let mut out = PathBuf::from("capture.png");
    for arg in std::env::args().skip(1) {
        if let Some(v) = arg.strip_prefix("--title=") {
            title = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--out=") {
            out = PathBuf::from(v);
        } else {
            eprintln!("unknown argument: {arg}");
            return ExitCode::FAILURE;
        }
    }

    let matcher = title.map_or_else(TitleMatcher::dead_by_daylight, |t| TitleMatcher::containing([t]));
    let mut source = GameWindowCapture::new(matcher);

    let started = Instant::now();
    let frame = match source.capture() {
        Ok(Some(frame)) => frame,
        Ok(None) => {
            eprintln!("no matching window captured");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "{}x{} in {} ms",
        frame.width(),
        frame.height(),
        started.elapsed().as_millis()
    );

    if let Err(e) = image::save_buffer(
        &out,
        frame.data(),
        frame.width(),
        frame.height(),
        image::ColorType::Rgba8,
    ) {
        eprintln!("cannot write {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    println!("saved {}", out.display());
    ExitCode::SUCCESS
}
