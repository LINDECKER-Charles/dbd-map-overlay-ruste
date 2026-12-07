//! Runs the production OCR engine on an image (or every image of a folder) and
//! prints what it reads, with timings. Port of upstream `scripts/ocr-test.js`.
//!
//! ```text
//! cargo run --release -p dbd-ocr --example ocr_test -- <image-or-folder>
//!     [--lang=all] [--roi=x,y[,w,h]] [--models-dir=DIR] [--repeat=N]
//! ```
//!
//! Models are downloaded to `--models-dir` (default: `$OCR_MODELS_DIR`, else
//! `<workspace>/target/ocr-models`) on first use.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dbd_detector::{OcrEngine, RgbaFrame, Roi};
use dbd_ocr::{PaddleOcr, models_dir_or_env};

struct Options {
    language: String,
    roi: Roi,
    models_dir: PathBuf,
    repeat: usize,
    targets: Vec<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let default_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ocr-models");
    let mut options = Options {
        language: "all".to_owned(),
        roi: Roi::FULL,
        models_dir: models_dir_or_env(default_dir),
        repeat: 1,
        targets: Vec::new(),
    };
    for arg in std::env::args().skip(1) {
        if let Some(language) = arg.strip_prefix("--lang=") {
            language.clone_into(&mut options.language);
        } else if let Some(roi) = arg.strip_prefix("--roi=") {
            options.roi = parse_roi(roi)?;
        } else if let Some(dir) = arg.strip_prefix("--models-dir=") {
            options.models_dir = PathBuf::from(dir);
        } else if let Some(repeat) = arg.strip_prefix("--repeat=") {
            options.repeat = repeat.parse::<usize>().map_err(|e| format!("--repeat: {e}"))?.max(1);
        } else {
            options.targets.push(PathBuf::from(arg));
        }
    }
    if options.targets.is_empty() {
        return Err(
            "usage: ocr_test <image-or-folder> [--lang=eng] [--roi=x,y,w,h] [--models-dir=DIR] [--repeat=N]".into(),
        );
    }
    Ok(options)
}

/// `x,y` or `x,y,w,h` in frame fractions; a missing size extends to the edge.
fn parse_roi(text: &str) -> Result<Roi, String> {
    let values = text
        .split(',')
        .map(|v| v.trim().parse::<f64>().map_err(|e| format!("--roi: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    match values[..] {
        [x, y] => Ok(Roi {
            x,
            y,
            width: None,
            height: None,
        }),
        [x, y, w, h] => Ok(Roi::new(x, y, w, h)),
        _ => Err("--roi expects x,y or x,y,w,h".into()),
    }
}

fn images_in(target: &Path) -> Result<Vec<PathBuf>, String> {
    if target.is_file() {
        return Ok(vec![target.to_owned()]);
    }
    let entries = std::fs::read_dir(target).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"))
        })
        .collect();
    files.sort();
    Ok(files)
}

fn load_frame(path: &Path) -> Result<RgbaFrame, String> {
    let image = image::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    RgbaFrame::new(width, height, image.into_raw()).ok_or_else(|| format!("{}: empty image", path.display()))
}

fn run() -> Result<(), String> {
    let options = parse_args()?;
    let files = options
        .targets
        .iter()
        .map(|t| images_in(t))
        .collect::<Result<Vec<_>, _>>()?
        .concat();
    println!(
        "OCR test — lang={} roi={} models={}",
        options.language,
        if options.roi == Roi::FULL {
            "full frame".to_owned()
        } else {
            format!("{:?}", options.roi)
        },
        options.models_dir.display()
    );

    let ocr = PaddleOcr::new(&options.models_dir);
    println!("Preparing models for \"{}\"...", options.language);
    let started = Instant::now();
    ocr.prepare(&options.language, &|p| {
        print!(
            "\r  downloading {}: {:.1}/{:.1} MB   ",
            p.model_id,
            p.received_bytes as f64 / 1e6,
            p.total_bytes as f64 / 1e6
        );
        let _ = std::io::stdout().flush();
    })
    .map_err(|e| e.to_string())?;
    println!("Models ready in {} ms\n", started.elapsed().as_millis());

    for file in files {
        let decode_started = Instant::now();
        let frame = load_frame(&file)?;
        let decode_ms = decode_started.elapsed().as_millis();
        let mut times = Vec::with_capacity(options.repeat);
        let mut last = None;
        for _ in 0..options.repeat {
            let started = Instant::now();
            last = Some(ocr.recognize_detailed(&frame, options.roi).map_err(|e| e.to_string())?);
            times.push(started.elapsed().as_millis().to_string());
        }
        let output = last.unwrap_or_default();
        println!(
            "{}  {}x{}  decode {decode_ms} ms  ocr {} ms  boxes={}",
            file.file_name().unwrap_or_default().to_string_lossy(),
            frame.width(),
            frame.height(),
            times.join("/"),
            output.items.len()
        );
        if output.items.is_empty() {
            println!("    <nothing read>");
        }
        for item in &output.items {
            println!("    {} ({:.3})", item.text, item.confidence);
        }
    }
    ocr.dispose();
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("OCR test failed: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}
