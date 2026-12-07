//! Port of upstream `test/ocr/model-store.test.js`, against a local HTTP server.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dbd_detector::{DownloadProgress, OcrErrorCode};
use dbd_ocr::{AssetKind, DictionaryFormat, ModelAsset, ModelSource, ModelStore};

const ONNX_BYTES: &[u8] = b"not really onnx, just bytes for the extractor";
const YML: &str =
    "Global:\n  model_name: tiny_rec\nPostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - a\n  - b\n  - c\n";

fn tar_entry(name: &str, content: &[u8], type_flag: u8) -> Vec<u8> {
    let mut entry = vec![0u8; 512];
    entry[..name.len()].copy_from_slice(name.as_bytes());
    entry[124..136].copy_from_slice(format!("{:011o}\0", content.len()).as_bytes());
    entry[156] = type_flag;
    entry.extend_from_slice(content);
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

fn archive() -> Vec<u8> {
    let mut tar = tar_entry("tiny_rec/inference.onnx", ONNX_BYTES, b'0');
    tar.extend(tar_entry("tiny_rec/inference.yml", YML.as_bytes(), b'0'));
    tar.extend(tar_entry("tiny_rec/PaxHeader/ignored", b"ignored", b'x'));
    tar.extend([0u8; 1024]);
    tar
}

/// Serves fixed bodies by path (404 otherwise) and records every request path.
struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(routes: Vec<(&str, Vec<u8>)>) -> Self {
        let routes: HashMap<String, Vec<u8>> = routes.into_iter().map(|(p, b)| (p.to_owned(), b)).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).map_or(true, |n| n == 0) || header == "\r\n" {
                        break;
                    }
                }
                let path = request_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                log.lock().unwrap().push(path.clone());
                let response = match routes.get(&path) {
                    Some(body) => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(body);
                        r
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&response);
            }
        });
        Self { base, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn tiny_asset(kind: AssetKind, url: String) -> ModelAsset {
    ModelAsset {
        id: "tiny_rec".into(),
        kind,
        url: url.into(),
        bytes: ONNX_BYTES.len() as u64,
    }
}

fn only_tar(asset: &ModelAsset) -> Vec<ModelSource> {
    vec![ModelSource::Tar {
        label: "local archive".into(),
        url: asset.url.to_string(),
        attempts: 1,
    }]
}

fn files(label: &str, base: String, dictionary: &str, format: DictionaryFormat) -> ModelSource {
    ModelSource::Files {
        label: label.into(),
        base,
        dictionary: dictionary.into(),
        format,
        attempts: 1,
    }
}

fn no_progress(_: DownloadProgress) {}

#[test]
fn ensure_downloads_unpacks_and_caches_a_model() {
    let server = Server::start(vec![("/tiny_rec.tar", archive())]);
    let dir = tempfile::tempdir().unwrap();
    let store = ModelStore::with_sources(dir.path(), only_tar);
    let asset = tiny_asset(AssetKind::Recognition, format!("{}/tiny_rec.tar", server.base));

    assert!(!store.has(&asset));
    let progress = Mutex::new(Vec::new());
    let loaded = store.ensure(&asset, &|p| progress.lock().unwrap().push(p)).unwrap();

    assert!(store.has(&asset));
    assert_eq!(std::fs::read(&loaded.model_path).unwrap(), ONNX_BYTES);
    assert_eq!(
        loaded.dictionary.as_deref(),
        Some(&["a", "b", "c", " "].map(String::from)[..])
    );
    assert_eq!(loaded.model_path, dir.path().join("tiny_rec").join("inference.onnx"));
    let progress = progress.into_inner().unwrap();
    assert!(!progress.is_empty(), "download progress should be reported");
    assert_eq!(progress.last().unwrap().model_id, "tiny_rec");
    assert!(!dir.path().join("tiny_rec").join("inference.onnx.tmp").exists());

    store.ensure(&asset, &no_progress).unwrap();
    assert_eq!(server.requests().len(), 1, "the second call must come from the cache");
}

#[test]
fn a_truncated_download_is_rejected_and_the_next_source_is_tried() {
    let server = Server::start(vec![
        ("/short/inference.onnx", ONNX_BYTES[..5].to_vec()),
        ("/short/inference.yml", YML.as_bytes().to_vec()),
        ("/tiny_rec.tar", archive()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let base = server.base.clone();
    let store = ModelStore::with_sources(dir.path(), move |asset| {
        let mut sources = vec![files(
            "short mirror",
            format!("{base}/short"),
            "inference.yml",
            DictionaryFormat::Yaml,
        )];
        sources.extend(only_tar(asset));
        sources
    });
    let asset = tiny_asset(AssetKind::Recognition, format!("{}/tiny_rec.tar", server.base));
    let loaded = store.ensure(&asset, &no_progress).unwrap();
    assert_eq!(std::fs::read(loaded.model_path).unwrap().len(), ONNX_BYTES.len());
    assert!(server.requests().contains(&"/tiny_rec.tar".to_owned()));
}

#[test]
fn a_recognition_model_without_its_dictionary_is_a_failed_source() {
    let server = Server::start(vec![("/nodict/inference.onnx", ONNX_BYTES.to_vec())]);
    let dir = tempfile::tempdir().unwrap();
    let base = server.base.clone();
    let store = ModelStore::with_sources(dir.path(), move |_| {
        vec![files(
            "no-dict mirror",
            format!("{base}/nodict"),
            "dict.txt",
            DictionaryFormat::Text,
        )]
    });
    let asset = tiny_asset(AssetKind::Recognition, format!("{}/missing.tar", server.base));
    let err = store.ensure(&asset, &no_progress).unwrap_err();
    assert_eq!(err.code, OcrErrorCode::OcrModelDownloadFailed);
    assert_eq!(err.model_id.as_deref(), Some("tiny_rec"));
    assert!(err.message.contains("without its dictionary"), "{}", err.message);
    assert!(!store.has(&asset));
    assert!(!dir.path().join("tiny_rec").join("inference.onnx").exists());
}

#[test]
fn a_detection_model_needs_no_dictionary() {
    let server = Server::start(vec![("/det/inference.onnx", ONNX_BYTES.to_vec())]);
    let dir = tempfile::tempdir().unwrap();
    let base = server.base.clone();
    let store = ModelStore::with_sources(dir.path(), move |_| {
        vec![files(
            "det mirror",
            format!("{base}/det"),
            "dict.txt",
            DictionaryFormat::Text,
        )]
    });
    let asset = ModelAsset {
        id: "tiny_det".into(),
        ..tiny_asset(AssetKind::Detection, String::new())
    };
    let loaded = store.ensure(&asset, &no_progress).unwrap();
    assert_eq!(loaded.dictionary, None);
    assert!(store.has(&asset));
}

#[test]
fn a_mirror_dict_txt_with_windows_line_endings_is_split_cleanly() {
    let server = Server::start(vec![
        ("/m/inference.onnx", ONNX_BYTES.to_vec()),
        ("/m/dict.txt", b"a\r\nb\r\nc\r\n ".to_vec()),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let base = server.base.clone();
    let store = ModelStore::with_sources(dir.path(), move |_| {
        vec![files("mirror", format!("{base}/m"), "dict.txt", DictionaryFormat::Text)]
    });
    let loaded = store
        .ensure(&tiny_asset(AssetKind::Recognition, String::new()), &no_progress)
        .unwrap();
    assert_eq!(loaded.dictionary.unwrap(), ["a", "b", "c", " "]);
}

#[test]
fn not_found_skips_the_rest_of_a_source_s_attempts() {
    let server = Server::start(vec![("/tiny_rec.tar", archive())]);
    let dir = tempfile::tempdir().unwrap();
    let base = server.base.clone();
    let store = ModelStore::with_sources(dir.path(), move |asset| {
        vec![
            ModelSource::Files {
                label: "gone".into(),
                base: format!("{base}/gone"),
                dictionary: "inference.yml".into(),
                format: DictionaryFormat::Yaml,
                attempts: 3,
            },
            only_tar(asset).remove(0),
        ]
    })
    .with_retry_backoff(Duration::from_secs(60));
    let asset = tiny_asset(AssetKind::Recognition, format!("{}/tiny_rec.tar", server.base));
    store.ensure(&asset, &no_progress).unwrap();
    assert_eq!(server.requests(), ["/gone/inference.onnx", "/tiny_rec.tar"]);
}

#[test]
fn every_failure_is_listed_in_the_final_error() {
    let server = Server::start(vec![]);
    let dir = tempfile::tempdir().unwrap();
    let store = ModelStore::with_sources(dir.path(), only_tar).with_retry_backoff(Duration::ZERO);
    let asset = tiny_asset(AssetKind::Recognition, format!("{}/missing.tar", server.base));
    let err = store.ensure(&asset, &no_progress).unwrap_err();
    assert_eq!(err.code, OcrErrorCode::OcrModelDownloadFailed);
    assert_eq!(
        err.message,
        "Could not download OCR model tiny_rec. Tried 1 attempt(s): local archive: HTTP 404"
    );
}

#[test]
fn a_truncated_or_dictionary_less_model_on_disk_counts_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let store = ModelStore::new(dir.path());
    let asset = ModelAsset {
        bytes: 1000,
        ..tiny_asset(AssetKind::Recognition, String::new())
    };
    let model_dir = store.dir_for("tiny_rec");
    std::fs::create_dir_all(&model_dir).unwrap();
    std::fs::write(model_dir.join("inference.onnx"), vec![0u8; 500]).unwrap();
    std::fs::write(model_dir.join("dict.txt"), "a").unwrap();
    assert!(!store.has(&asset), "half the expected size is a partial download");

    std::fs::write(model_dir.join("inference.onnx"), vec![0u8; 1000]).unwrap();
    assert!(store.has(&asset));

    std::fs::remove_file(model_dir.join("dict.txt")).unwrap();
    assert!(!store.has(&asset), "a recognition model without dict.txt is unusable");

    store.remove("tiny_rec").unwrap();
    assert!(!model_dir.exists());
    store.remove("tiny_rec").unwrap();
}
