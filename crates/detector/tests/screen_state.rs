//! Port of upstream `test/map-detector/screen-state.test.js`, plus the
//! reference measurements of `docs/upstream/detection.md` §4.4.
//!
//! Fixture tests read the upstream captures from `DBD_FIXTURES_DIR` (default:
//! the upstream clone next to the workspace) and are skipped, with a message,
//! when they are absent.

use std::path::PathBuf;

use dbd_detector::RgbaFrame;
use dbd_detector::screen_state::{BarScan, BarVerdict, has_filled_progress_bar, scan_progress_bar};

fn fixtures_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("DBD_FIXTURES_DIR").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../dbd-map-overlay-upstream/test/fixtures/map-detector")
        },
        PathBuf::from,
    );
    if dir.is_dir() {
        Some(dir)
    } else {
        eprintln!(
            "skipped: fixtures dir {} not found (set DBD_FIXTURES_DIR)",
            dir.display()
        );
        None
    }
}

fn load(dir: &std::path::Path, name: &str) -> RgbaFrame {
    let img = image::open(dir.join(name))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .to_rgba8();
    let (w, h) = img.dimensions();
    RgbaFrame::new(w, h, img.into_raw()).unwrap()
}

fn scan(dir: &std::path::Path, name: &str) -> BarScan {
    scan_progress_bar(&load(dir, name)).unwrap()
}

/// `Math.round`.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// Solid background with an optional white bar in the bottom quarter, sized as
/// a fraction of the scan width (upstream `syntheticFrame`).
fn synthetic_frame(
    background: [u8; 3],
    bar_width_frac: Option<f64>,
    bar_y_frac: f64,
    bar_height_frac: f64,
) -> RgbaFrame {
    let (width, height) = (1920_usize, 1080_usize);
    let (w, h) = (width as f64, height as f64);
    let mut data: Vec<u8> = std::iter::repeat_n([background[0], background[1], background[2], 255], width * height)
        .flatten()
        .collect();
    if let Some(frac) = bar_width_frac {
        let (scan_x, scan_w) = (w * 0.15, w * 0.7);
        let bar_w = js_round(scan_w * frac);
        let bar_x = js_round(scan_x + (scan_w - bar_w) / 2.0) as usize;
        let bar_y = js_round(h * bar_y_frac) as usize;
        let bar_h = js_round(h * bar_height_frac).max(2.0) as usize;
        for y in bar_y..(bar_y + bar_h).min(height) {
            for x in bar_x..(bar_x + bar_w as usize).min(width) {
                data[(y * width + x) * 4..][..3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
    RgbaFrame::new(width as u32, height as u32, data).unwrap()
}

/// A font-free stand-in for a text line: a white triangle 6 rows tall whose base
/// is 35 % of the scan width, on near-black (upstream `spikeFrame`).
fn spike_frame() -> RgbaFrame {
    let (width, height) = (1920_usize, 1080_usize);
    let (w, h) = (width as f64, height as f64);
    let mut data: Vec<u8> = std::iter::repeat_n([8, 8, 8, 255], width * height).flatten().collect();
    let (scan_x, scan_w) = (w * 0.15, w * 0.7);
    let base_w = js_round(scan_w * 0.35);
    let cx = js_round(scan_x + scan_w / 2.0);
    let base_y = js_round(h * 0.9);
    let taper = 6.0;
    let apex_y = base_y - taper;
    for y in apex_y as usize..base_y as usize {
        let half = (y as f64 + 0.5 - apex_y) / taper * base_w / 2.0;
        for x in 0..width {
            if (x as f64 + 0.5 - cx).abs() <= half {
                data[(y * width + x) * 4..][..3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
    RgbaFrame::new(width as u32, height as u32, data).unwrap()
}

#[test]
fn finds_the_bar_on_the_real_loading_screen_at_100_percent_ui_scale() {
    let Some(dir) = fixtures_dir() else { return };
    assert!(has_filled_progress_bar(&load(&dir, "loading-screen-100.png")));
}

#[test]
fn finds_the_bar_on_the_real_loading_screen_at_70_percent_ui_scale() {
    let Some(dir) = fixtures_dir() else { return };
    assert!(has_filled_progress_bar(&load(&dir, "loading-screen-70.png")));
}

#[test]
fn does_not_find_a_bar_on_the_boot_splash() {
    let Some(dir) = fixtures_dir() else { return };
    assert!(!has_filled_progress_bar(&load(&dir, "boot-splash.png")));
}

#[test]
fn does_not_false_positive_on_normal_ui_screens() {
    let Some(dir) = fixtures_dir() else { return };
    for name in [
        "menu-open.png",
        "lobby-public.png",
        "lobby-custom.png",
        "gameplay-100.png",
        "gameplay-public-2.png",
        "endgame-public-scoreboard.png",
        "offering-screen.png",
    ] {
        assert!(
            !has_filled_progress_bar(&load(&dir, name)),
            "{name} should NOT read as a loading bar"
        );
    }
}

#[test]
fn does_not_false_positive_on_the_client_boot_screens() {
    let Some(dir) = fixtures_dir() else { return };
    for name in ["boot-autosave-notice.png", "boot-epilepsy-warning.png"] {
        let s = scan(&dir, name);
        assert_eq!(s.verdict, BarVerdict::NoPlateau, "{name}: {s:?}");
    }
}

#[test]
fn an_isolated_bar_reads_the_same_regardless_of_background_color() {
    // Dark, colourful event backgrounds: sharp greys 10 / 34 / 30 / 35, all under 40.
    for bg in [[10, 10, 10], [65, 18, 12], [10, 35, 14], [44, 34, 8]] {
        let frame = synthetic_frame(bg, Some(0.4), 0.9, 0.01);
        assert!(has_filled_progress_bar(&frame), "bar against rgb{bg:?}");
    }
}

#[test]
fn rejects_a_bar_that_is_too_wide() {
    let s = scan_progress_bar(&synthetic_frame([10, 10, 10], Some(1.0), 0.9, 0.01)).unwrap();
    assert_eq!(s.verdict, BarVerdict::FillOutOfRange, "{s:?}");
}

#[test]
fn rejects_a_bounded_width_bright_area_with_no_isolation() {
    // Same width as a bar, but filling the whole bottom quarter.
    let s = scan_progress_bar(&synthetic_frame([10, 10, 10], Some(0.4), 0.75, 0.25)).unwrap();
    assert_eq!(s.verdict, BarVerdict::NotIsolated, "{s:?}");
}

#[test]
fn rejects_an_isolated_spike_that_tapers_instead_of_holding_a_plateau() {
    let s = scan_progress_bar(&spike_frame()).unwrap();
    assert_eq!(s.verdict, BarVerdict::NoPlateau, "{s:?}");
}

/// Upstream compares raw RGBA captures with their PNG. Rust only has raw
/// frames, so this pins the property that made them equal: alpha is ignored
/// (not premultiplied).
#[test]
fn alpha_is_ignored_so_every_capture_classifies_like_its_opaque_version() {
    let Some(dir) = fixtures_dir() else { return };
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| {
            std::path::Path::new(n)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        })
        .collect();
    names.sort();
    assert_eq!(names.len(), 21);
    for name in names {
        let frame = load(&dir, &name);
        let mut transparent = frame.data().to_vec();
        for px in transparent.as_chunks_mut::<4>().0 {
            px[3] = 0;
        }
        let transparent = RgbaFrame::new(frame.width(), frame.height(), transparent).unwrap();
        assert_eq!(scan_progress_bar(&frame), scan_progress_bar(&transparent), "{name}");
    }
}

/// §4.4: measurements taken with sharp on the upstream algorithm.
#[test]
fn reference_measurements_match_the_sharp_run() {
    let Some(dir) = fixtures_dir() else { return };
    let close = |a: f64, b: f64| (a - b).abs() <= 0.002;

    // (fixture, peak, avg nearby, plateau rows, min plateau rows, verdict)
    let detailed = [
        ("loading-screen-100.png", 0.502, 0.000, 32, BarVerdict::Bar),
        ("loading-screen-70.png", 0.353, 0.000, 22, BarVerdict::Bar),
        ("boot-splash.png", 0.223, 0.090, 68, BarVerdict::NotIsolated),
        ("boot-autosave-notice.png", 0.234, 0.000, 8, BarVerdict::NoPlateau),
        ("boot-epilepsy-warning.png", 0.504, 0.017, 6, BarVerdict::NoPlateau),
        ("offering-screen.png", 0.519, 0.421, 85, BarVerdict::NotIsolated),
        ("menu-open.png", 0.858, 0.000, 1, BarVerdict::FillOutOfRange),
    ];
    for (name, peak, avg, plateau, verdict) in detailed {
        let s = scan(&dir, name);
        assert!(close(s.peak, peak), "{name}: peak {}", s.peak);
        assert!(close(s.avg_nearby, avg), "{name}: avg nearby {}", s.avg_nearby);
        assert_eq!(s.plateau_rows, plateau, "{name}");
        assert_eq!(s.min_plateau_rows, 11, "{name}");
        assert_eq!(s.verdict, verdict, "{name}");
    }
    // Absolute y of the bar row: the 70 % UI Scale bar sits lower.
    assert_eq!(scan(&dir, "loading-screen-100.png").peak_row + 1620, 1935);
    assert_eq!(scan(&dir, "loading-screen-70.png").peak_row + 1620, 2001);

    let too_full = [
        ("lobby-custom.png", 1.000),
        ("lobby-custom-killer-2.png", 0.810),
        ("lobby-custom-one-player.png", 0.808),
        ("lobby-custom-survivor.png", 1.000),
        ("lobby-public.png", 1.000),
        ("gameplay-100.png", 1.000),
        ("gameplay-public-2.png", 0.725),
        ("map-name-crop-forgotten-ruins.png", 0.997),
        ("map-name-crop-freddy-fazbears-pizza.png", 0.978),
    ];
    for (name, peak) in too_full {
        let s = scan(&dir, name);
        assert!(close(s.peak, peak), "{name}: peak {}", s.peak);
        assert_eq!(s.verdict, BarVerdict::FillOutOfRange, "{name}");
    }
    for name in [
        "endgame-custom-scoreboard.png",
        "endgame-public-bloodpoints.png",
        "endgame-public-grade.png",
        "endgame-public-level.png",
        "endgame-public-scoreboard.png",
    ] {
        let s = scan(&dir, name);
        assert!((0.995..=1.0).contains(&s.peak), "{name}: peak {}", s.peak);
        assert_eq!(s.verdict, BarVerdict::FillOutOfRange, "{name}");
    }
}
