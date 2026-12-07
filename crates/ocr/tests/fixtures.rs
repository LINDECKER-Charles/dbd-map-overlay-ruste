//! Real-model tests, ported from upstream `test/ocr/ocr-service.test.js` and
//! `test/helpers/ocr.js`. They need the upstream fixtures and the models:
//!
//! - fixtures: `$DBD_FIXTURES_DIR`, default `<workspace>/../dbd-map-overlay-upstream/test/fixtures/map-detector`;
//! - models: `$DBD_OCR_MODELS_DIR`, default `<workspace>/target/ocr-models`
//!   (`cargo run --release -p dbd-ocr --example ocr_test -- <image> --lang=all` downloads them all).
//!
//! When either is missing each test prints why and passes without checking anything,
//! except the model-rejection test on garbage files, which needs neither.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread;

use dbd_detector::{OcrEngine, OcrErrorCode, RgbaFrame, Roi, TextRecognizer};
use dbd_ocr::{DETECTION_MODEL, ModelAsset, ModelStore, OcrOutput, PaddleOcr, RecognitionKey};

/// Every fixture is an English client capture.
const FIXTURE_LANGUAGE: &str = "eng";
const FORGOTTEN_RUINS: &str = "map-name-crop-forgotten-ruins.png";
const FREDDY: &str = "map-name-crop-freddy-fazbears-pizza.png";
const ENDGAME_SCOREBOARD: &str = "endgame-public-scoreboard.png";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir_from_env(var: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map_or(default, PathBuf::from)
}

fn fixtures_dir() -> PathBuf {
    dir_from_env(
        "DBD_FIXTURES_DIR",
        workspace_root().join("../dbd-map-overlay-upstream/test/fixtures/map-detector"),
    )
}

fn models_dir() -> PathBuf {
    dir_from_env("DBD_OCR_MODELS_DIR", workspace_root().join("target/ocr-models"))
}

/// Why the tests cannot run, or `None` when fixtures and models are there.
fn skip_reason() -> Option<String> {
    let fixtures = fixtures_dir();
    if !fixtures.join(FORGOTTEN_RUINS).is_file() {
        return Some(format!(
            "fixtures missing from {} (set DBD_FIXTURES_DIR)",
            fixtures.display()
        ));
    }
    let store = ModelStore::new(models_dir());
    let missing: Vec<String> = RecognitionKey::Latin
        .assets()
        .iter()
        .filter(|asset| !store.has(asset))
        .map(|asset| asset.id.to_string())
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "OCR models missing from {dir} ({}); run `cargo run --release -p dbd-ocr --example ocr_test -- <image> --lang=all --models-dir={dir}` once, or point DBD_OCR_MODELS_DIR at existing models",
            missing.join(", "),
            dir = models_dir().display(),
        )
    })
}

macro_rules! require_models {
    () => {
        if let Some(reason) = skip_reason() {
            eprintln!("skipped: {reason}");
            return;
        }
    };
}

fn load_fixture(name: &str) -> RgbaFrame {
    let image = image::open(fixtures_dir().join(name))
        .expect("fixture decodes")
        .to_rgba8();
    let (width, height) = image.dimensions();
    RgbaFrame::new(width, height, image.into_raw()).expect("non-empty fixture")
}

/// One engine shared by the tests, like upstream's module-level service.
fn shared_engine() -> &'static PaddleOcr {
    static ENGINE: OnceLock<PaddleOcr> = OnceLock::new();
    ENGINE.get_or_init(|| new_engine(FIXTURE_LANGUAGE))
}

fn new_engine(language: &str) -> PaddleOcr {
    let ocr = PaddleOcr::new(models_dir());
    ocr.prepare(language, &|_| {}).expect("models load");
    ocr
}

fn matches_words(text: &str, words: &[&str]) -> bool {
    let squashed: String = text.split_whitespace().collect::<String>().to_uppercase();
    squashed.contains(&words.concat().to_uppercase())
}

#[test]
fn reads_a_map_name_crop_into_text_items_with_confidences() {
    require_models!();
    let output = shared_engine()
        .recognize_detailed(&load_fixture(FORGOTTEN_RUINS), Roi::FULL)
        .unwrap();
    assert!(
        output.items.len() >= 2,
        "expected the map and realm lines, got {output:?}"
    );
    assert!(matches_words(&output.text, &["FORGOTTEN", "RUINS"]), "{}", output.text);
    for item in &output.items {
        assert!(
            item.confidence > 0.5 && item.confidence <= 1.0,
            "unexpected confidence {}",
            item.confidence
        );
    }
}

#[test]
fn crops_a_fractional_roi_before_recognising() {
    require_models!();
    let ocr = shared_engine();
    // Bottom-right corner of an 8K end-of-match frame: the CONTINUE button, nothing else.
    let corner = Roi {
        x: 0.75,
        y: 0.9,
        width: None,
        height: None,
    };
    let lines = ocr.recognize(&load_fixture(ENDGAME_SCOREBOARD), corner).unwrap();
    let texts: Vec<String> = lines.iter().map(|l| l.text.trim().to_uppercase()).collect();
    assert_eq!(texts, ["CONTINUE"]);
    assert!(
        lines[0].confidence >= 0.85,
        "the end-of-match detector needs CONFIDENT_MIN: {lines:?}"
    );

    let nothing = ocr
        .recognize(&load_fixture(FORGOTTEN_RUINS), Roi::new(0.0, 0.0, 0.1, 0.2))
        .unwrap();
    assert!(nothing.is_empty(), "{nothing:?}");
}

#[test]
fn keeps_working_after_dispose() {
    require_models!();
    let ocr = new_engine(FIXTURE_LANGUAGE);
    let frame = load_fixture(FREDDY);
    assert_ne!(ocr.recognize(&frame, Roi::FULL).unwrap().len(), 0);

    ocr.dispose();

    let second = ocr.recognize_detailed(&frame, Roi::FULL).unwrap();
    assert!(!second.items.is_empty(), "OCR must come back after dispose()");
    assert!(matches_words(&second.text, &["FREDDY", "FAZBEAR"]), "{}", second.text);
}

#[test]
fn serves_concurrent_calls_without_interleaving() {
    require_models!();
    let ocr = Arc::new(new_engine(FIXTURE_LANGUAGE));
    let expected: [(&str, &[&str]); 3] = [
        (FORGOTTEN_RUINS, &["FORGOTTEN", "RUINS"]),
        (FREDDY, &["FREDDY", "FAZBEAR"]),
        (FORGOTTEN_RUINS, &["FORGOTTEN", "RUINS"]),
    ];
    let readers: Vec<_> = expected
        .iter()
        .map(|&(name, _)| {
            let ocr = Arc::clone(&ocr);
            let frame = load_fixture(name);
            thread::spawn(move || ocr.recognize_detailed(&frame, Roi::FULL).unwrap())
        })
        .collect();
    for (reader, (name, words)) in readers.into_iter().zip(expected) {
        let output = reader.join().unwrap();
        assert!(matches_words(&output.text, words), "{name}: {}", output.text);
    }
}

/// Upstream compares its worker thread with the in-process engine; here the
/// equivalent guarantee is that independent engines read identically.
#[test]
fn independent_engines_read_identically() {
    require_models!();
    let frame = load_fixture(FORGOTTEN_RUINS);
    let first: OcrOutput = shared_engine().recognize_detailed(&frame, Roi::FULL).unwrap();
    let second = new_engine(FIXTURE_LANGUAGE)
        .recognize_detailed(&frame, Roi::FULL)
        .unwrap();
    assert_eq!(first, second);
}

#[test]
fn reads_the_map_name_region_of_a_full_4k_frame() {
    require_models!();
    // The map-name crops are 648 px high, the MAP_NAME_ROI height of a 4K frame: pasted at the ROI
    // origin of a black 3840x2160 frame they exercise the crop path at the detector's real geometry.
    let crop = load_fixture(FREDDY);
    let mut canvas = image::RgbaImage::new(3840, 2160);
    let pasted = image::RgbaImage::from_raw(crop.width(), crop.height(), crop.data().to_vec()).unwrap();
    image::imageops::replace(&mut canvas, &pasted, 0, 1404);
    let frame = RgbaFrame::new(3840, 2160, canvas.into_raw()).unwrap();
    let in_frame = shared_engine()
        .recognize_detailed(&frame, Roi::new(0.0, 0.65, 0.85, 0.30))
        .unwrap();
    assert!(
        matches_words(&in_frame.text, &["FREDDY", "FAZBEAR"]),
        "{}",
        in_frame.text
    );
    let alone = shared_engine().recognize_detailed(&crop, Roi::FULL).unwrap();
    assert_eq!(
        in_frame.items.iter().map(|i| &i.text).collect::<Vec<_>>(),
        alone.items.iter().map(|i| &i.text).collect::<Vec<_>>()
    );
}

#[test]
fn all_languages_fall_back_to_the_first_script_group_that_reads_something() {
    require_models!();
    let store = ModelStore::new(models_dir());
    if RecognitionKey::ALL
        .iter()
        .flat_map(|k| k.assets())
        .any(|asset| !store.has(&asset))
    {
        eprintln!(
            "skipped: the `all` fallback needs every recognition model in {}",
            models_dir().display()
        );
        return;
    }
    let output = new_engine("all")
        .recognize_detailed(&load_fixture(FREDDY), Roi::FULL)
        .unwrap();
    assert!(matches_words(&output.text, &["FREDDY", "FAZBEAR"]), "{}", output.text);
}

/// Places `bytes` (or the real model when `None`) as `asset` in `dir`, with the real `dict.txt` for recognisers.
fn install(dir: &Path, asset: &ModelAsset, bytes: Option<Vec<u8>>) {
    let target = dir.join(&*asset.id);
    std::fs::create_dir_all(&target).unwrap();
    let source = models_dir().join(&*asset.id);
    let onnx = bytes.unwrap_or_else(|| std::fs::read(source.join("inference.onnx")).unwrap());
    std::fs::write(target.join("inference.onnx"), onnx).unwrap();
    if asset.kind == dbd_ocr::AssetKind::Recognition {
        let dictionary = std::fs::read(source.join("dict.txt")).unwrap_or_else(|_| b"a".to_vec());
        std::fs::write(target.join("dict.txt"), dictionary).unwrap();
    }
}

fn garbage(asset: &ModelAsset) -> Vec<u8> {
    vec![0u8; usize::try_from(asset.bytes).unwrap()]
}

#[test]
fn a_model_the_runtime_rejects_is_deleted_and_reported_corrupt() {
    // Garbage of the right size passes the store's checks and fails in ONNX Runtime; no network involved.
    let dir = tempfile::tempdir().unwrap();
    let latin = RecognitionKey::Latin.model();
    install(dir.path(), &DETECTION_MODEL, Some(garbage(&DETECTION_MODEL)));
    install(dir.path(), &latin, Some(garbage(&latin)));
    let err = PaddleOcr::new(dir.path()).prepare("eng", &|_| {}).unwrap_err();
    assert_eq!(err.code, OcrErrorCode::OcrModelCorrupt, "{err:?}");
    assert_eq!(err.model_id.as_deref(), Some("PP-OCRv5_mobile_det"));
    assert!(err.message.contains("removed for re-download"), "{}", err.message);
    assert!(
        !dir.path().join(&*DETECTION_MODEL.id).exists(),
        "the rejected model is deleted"
    );
}

#[test]
fn only_the_rejected_recogniser_is_deleted() {
    require_models!();
    let dir = tempfile::tempdir().unwrap();
    let latin = RecognitionKey::Latin.model();
    install(dir.path(), &DETECTION_MODEL, None);
    install(dir.path(), &latin, Some(garbage(&latin)));
    let err = PaddleOcr::new(dir.path()).prepare("eng", &|_| {}).unwrap_err();
    assert_eq!(
        (err.code, err.model_id.as_deref()),
        (OcrErrorCode::OcrModelCorrupt, Some(&*latin.id))
    );
    assert!(!dir.path().join(&*latin.id).exists());
    assert!(
        ModelStore::new(dir.path()).has(&DETECTION_MODEL),
        "the detector loaded fine and stays"
    );
}

#[test]
fn a_dictionary_that_does_not_match_the_model_classes_is_rejected() {
    require_models!();
    let dir = tempfile::tempdir().unwrap();
    let latin = RecognitionKey::Latin.model();
    install(dir.path(), &DETECTION_MODEL, None);
    install(dir.path(), &latin, None);
    let dictionary = dir.path().join(&*latin.id).join("dict.txt");
    let text = std::fs::read_to_string(&dictionary).unwrap();
    // Drop the first class: every later index shifts and the count no longer matches the model.
    let (_, rest) = text.split_once('\n').unwrap();
    std::fs::write(&dictionary, rest).unwrap();

    let err = PaddleOcr::new(dir.path()).prepare("eng", &|_| {}).unwrap_err();
    assert_eq!(
        (err.code, err.model_id.as_deref()),
        (OcrErrorCode::OcrModelCorrupt, Some(&*latin.id))
    );
    assert!(
        err.message.contains("838 output classes but 836 dictionary entries"),
        "{}",
        err.message
    );
}

/// Network: the official Paddle archive (last-resort source) unpacks to the same
/// model as HuggingFace. `cargo test -p dbd-ocr --test fixtures -- --ignored`.
#[test]
#[ignore = "downloads from the Paddle CDN"]
fn the_official_archive_holds_the_huggingface_model() {
    require_models!();
    let dir = tempfile::tempdir().unwrap();
    let store = ModelStore::with_sources(dir.path(), |asset| {
        dbd_ocr::default_sources(asset)
            .into_iter()
            .filter(|source| matches!(source, dbd_ocr::ModelSource::Tar { .. }))
            .collect()
    });
    for asset in RecognitionKey::Latin.assets() {
        let fetched = store.ensure(&asset, &|_| {}).unwrap();
        let reference = ModelStore::new(models_dir()).load(&asset).unwrap();
        assert_eq!(
            std::fs::read(&fetched.model_path).unwrap(),
            std::fs::read(&reference.model_path).unwrap(),
            "{}",
            asset.id
        );
        assert_eq!(fetched.dictionary, reference.dictionary, "{}", asset.id);
    }
}
