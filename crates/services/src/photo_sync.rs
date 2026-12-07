//! Map catalogue sync: keeps `<userData>/photo` aligned with the
//! `generated-pictures` branch (delete what the catalogue dropped, download
//! what is new or changed, MD5 verified before any replacement).
//!
//! Reference behaviour: `docs/upstream/shell.md` §7.2 and §7.2.1.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use futures::future::{BoxFuture, FutureExt, Shared};
use futures::stream::{self, StreamExt};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fs::{safe_join, with_suffix};

pub const ASSETS_BASE: &str =
    "https://raw.githubusercontent.com/LucaFontanot/dbd-map-overlay/refs/heads/generated-pictures";

/// Parallel image downloads during a sync.
const DOWNLOAD_CONCURRENCY: usize = 4;
const MD5_CACHE_NAME: &str = ".md5cache.json";

/// Progress notifications. Carries data only: the UI owns the wording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SyncProgress {
    CheckingCatalog,
    Updating {
        name: String,
        done: usize,
        total: usize,
    },
    /// Always the last notification of a run, whatever its outcome.
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum SyncError {
    /// An empty or unparseable catalogue would wipe every local map.
    #[error("empty catalog")]
    EmptyCatalog,
    #[error("{0}")]
    Network(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SyncReport {
    Ok {
        downloaded: usize,
        failed: usize,
        deleted: usize,
    },
    Failed {
        error: SyncError,
    },
}

type SharedRun = Shared<BoxFuture<'static, SyncReport>>;

/// Catalogue synchroniser. Cheap to clone; clones share the single-flight slot.
#[derive(Debug, Clone)]
pub struct PhotoSync {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    assets_base: String,
    root: PathBuf,
    running: Mutex<Option<SharedRun>>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhotoSync")
            .field("assets_base", &self.assets_base)
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl PhotoSync {
    pub fn new(http: reqwest::Client, assets_base: impl Into<String>, photo_root: PathBuf) -> Self {
        let assets_base = assets_base.into().trim_end_matches('/').to_owned();
        Self {
            inner: Arc::new(Inner {
                http,
                assets_base,
                root: photo_root,
                running: Mutex::new(None),
            }),
        }
    }

    /// Runs a sync, or joins the one already in flight. Joiners get the same
    /// report; only the callback of the call that started the run is invoked.
    /// The run is detached from its callers: dropping every caller does not
    /// abort a half-finished download batch.
    pub async fn run(&self, on_progress: impl Fn(SyncProgress) + Send + Sync + 'static) -> SyncReport {
        let shared = {
            let mut slot = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
            slot.get_or_insert_with(|| {
                let inner = Arc::clone(&self.inner);
                let task = tokio::spawn(async move {
                    let report = inner.sync(&on_progress).await;
                    on_progress(SyncProgress::Finished);
                    *inner.running.lock().unwrap_or_else(PoisonError::into_inner) = None;
                    report
                });
                async move {
                    task.await.unwrap_or_else(|e| SyncReport::Failed {
                        error: SyncError::Network(format!("sync task aborted: {e}")),
                    })
                }
                .boxed()
                .shared()
            })
            .clone()
        };
        shared.await
    }
}

/// Catalogue row: `{filePath: "maps/<Creator>/<Realm>/<Map>.png", md5}`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CatalogEntry {
    /// Key relative to the photo directory, `/`-separated, no leading `/`.
    key: String,
    /// `filePath` as published (not normalised), used to build the download URL.
    url: String,
    md5: String,
}

fn normalize_photo_key(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn parse_catalog_entry(row: &Value) -> Option<CatalogEntry> {
    let file_path = row.get("filePath")?.as_str()?;
    let md5 = row.get("md5")?.as_str()?;
    let normalized = file_path.replace('\\', "/");
    let key = normalize_photo_key(normalized.strip_prefix("maps/")?);
    (!key.is_empty()).then(|| CatalogEntry {
        key,
        url: file_path.to_owned(),
        md5: md5.to_owned(),
    })
}

struct Catalog {
    entries: Vec<CatalogEntry>,
    /// False when a row could not be parsed: it may name a local file.
    complete: bool,
}

impl Inner {
    async fn sync(&self, progress: &(impl Fn(SyncProgress) + Send + Sync)) -> SyncReport {
        progress(SyncProgress::CheckingCatalog);
        let catalog = match self.fetch_catalog().await {
            Ok(catalog) => catalog,
            Err(e) => {
                tracing::warn!("photo-sync: catalog unavailable: {e}");
                return SyncReport::Failed {
                    error: SyncError::Network(e.to_string()),
                };
            }
        };
        if catalog.entries.is_empty() {
            tracing::warn!("photo-sync: empty catalog, keeping local maps");
            return SyncReport::Failed {
                error: SyncError::EmptyCatalog,
            };
        }

        let local = match blocking(|root: PathBuf| compute_photo_hashes(&root), self.root.clone()).await {
            Ok(hashes) => hashes,
            Err(e) => {
                tracing::warn!("photo-sync: cannot hash local maps: {e}");
                return SyncReport::Failed {
                    error: SyncError::Network(e.to_string()),
                };
            }
        };

        let deleted = if catalog.complete {
            self.delete_dropped(&local, &catalog.entries).await
        } else {
            tracing::warn!("photo-sync: malformed catalog rows, skipping deletions");
            0
        };

        let local_by_key: HashMap<String, &str> = local
            .iter()
            .map(|(key, hash)| (normalize_photo_key(key), hash.as_str()))
            .collect();
        let pending: Vec<&CatalogEntry> = catalog
            .entries
            .iter()
            .filter(|entry| local_by_key.get(&entry.key).copied() != Some(entry.md5.as_str()))
            .collect();

        let total = pending.len();
        let done = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        stream::iter(pending)
            .for_each_concurrent(DOWNLOAD_CONCURRENCY, |entry| {
                let (done, failed) = (&done, &failed);
                async move {
                    progress(SyncProgress::Updating {
                        name: entry.key.rsplit('/').next().unwrap_or(&entry.key).to_owned(),
                        done: done.load(Ordering::Relaxed) + 1,
                        total,
                    });
                    if let Err(e) = self.download(entry).await {
                        failed.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!("photo-sync: download failed {}: {e}", entry.key);
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
            })
            .await;

        let failed = failed.into_inner();
        let report = SyncReport::Ok {
            downloaded: total - failed,
            failed,
            deleted,
        };
        if total > 0 || deleted > 0 {
            tracing::info!("photo-sync: {report:?}");
        }
        report
    }

    async fn fetch_catalog(&self) -> reqwest::Result<Catalog> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let body = self
            .http
            .get(format!("{}/images.json", self.assets_base))
            .query(&[("t", stamp.to_string())])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        // A non-array payload counts as an empty catalogue, as upstream.
        let rows = match serde_json::from_str::<Value>(&body) {
            Ok(Value::Array(rows)) => rows,
            _ => Vec::new(),
        };
        let entries: Vec<CatalogEntry> = rows.iter().filter_map(parse_catalog_entry).collect();
        Ok(Catalog {
            complete: entries.len() == rows.len(),
            entries,
        })
    }

    async fn delete_dropped(&self, local: &BTreeMap<String, String>, entries: &[CatalogEntry]) -> usize {
        let wanted: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let mut deleted = 0;
        for key in local
            .keys()
            .filter(|key| !wanted.contains(normalize_photo_key(key).as_str()))
        {
            let result = match safe_join(&self.root, key) {
                Ok(path) => match tokio::fs::remove_file(&path).await {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
                    _ => Ok(()),
                },
                Err(e) => Err(e.to_string()),
            };
            match result {
                Ok(()) => deleted += 1,
                Err(e) => tracing::warn!("photo-sync: cannot delete {key}: {e}"),
            }
        }
        deleted
    }

    async fn download(&self, entry: &CatalogEntry) -> Result<(), DownloadError> {
        let target = safe_join(&self.root, &entry.key)?;
        // `md5` is only a cache-buster, the check happens on the body.
        let bytes = self
            .http
            .get(format!("{}/{}", self.assets_base, entry.url))
            .query(&[("md5", entry.md5.as_str())])
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let actual = blocking(|bytes| Ok(md5_hex(&bytes)), bytes.clone()).await?;
        // Truncated or tampered copy: keep the local file, retry on the next sync.
        if actual != entry.md5 {
            return Err(DownloadError::Md5Mismatch);
        }
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part = with_suffix(&target, ".part");
        tokio::fs::write(&part, &bytes).await?;
        if let Err(e) = tokio::fs::rename(&part, &target).await {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e.into());
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
enum DownloadError {
    #[error("md5 mismatch")]
    Md5Mismatch,
    #[error(transparent)]
    Path(#[from] crate::fs::PathEscape),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Runs `job` on the blocking pool, folding a join failure into an I/O error.
async fn blocking<A, T>(job: impl FnOnce(A) -> io::Result<T> + Send + 'static, arg: A) -> io::Result<T>
where
    A: Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || job(arg))
        .await
        .map_err(io::Error::other)?
}

fn md5_hex(bytes: &[u8]) -> String {
    hex(&Md5::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn md5_file(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buf[..n]);
    }
}

fn is_cache_file(name: &str) -> bool {
    name.starts_with(MD5_CACHE_NAME)
}

/// Regular files under `root`, recursively. A missing root yields nothing.
fn walk_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir == root => return Ok(files),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}

/// `/Creator/Realm/Map.png`: always `/`-separated and rooted. `None` for names
/// that are not valid UTF-8 (they could never match a catalogue key).
fn key_of(root: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(root).ok()?;
    let mut key = String::new();
    for part in rel.components() {
        key.push('/');
        key.push_str(part.as_os_str().to_str()?);
    }
    Some(key)
}

fn is_part_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("part"))
}

fn base_name(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

/// Lists every map file under `root` as `/Creator/Realm/Map.png` keys, sorted.
/// Creates `root` when missing; skips the MD5 cache and `.part` leftovers.
///
/// Unlike upstream, keys always use `/` instead of the native separator.
pub async fn list_map_files(root: &Path) -> io::Result<Vec<String>> {
    tokio::fs::create_dir_all(root).await?;
    blocking(
        |root: PathBuf| {
            let mut keys: Vec<String> = walk_files(&root)?
                .iter()
                .filter_map(|file| key_of(&root, file))
                .filter(|key| !is_cache_file(base_name(key)) && !is_part_file(key))
                .collect();
            keys.sort_unstable();
            Ok(keys)
        },
        root.to_path_buf(),
    )
    .await
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheEntry {
    size: u64,
    #[serde(rename = "mtimeMs")]
    mtime_ms: f64,
    #[serde(default)]
    md5: String,
}

impl CacheEntry {
    fn matches(&self, size: u64, mtime_ms: f64) -> bool {
        !self.md5.is_empty() && self.size == size && self.mtime_ms.to_bits() == mtime_ms.to_bits()
    }
}

fn mtime_ms(meta: &std::fs::Metadata) -> io::Result<f64> {
    let since_epoch = meta.modified()?.duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
    Ok(since_epoch.as_secs_f64() * 1000.0)
}

/// MD5 of every file under `root`, keyed `/Creator/Realm/Map.png`. Unchanged
/// files (same size and mtime) reuse the hash stored in `<root>/.md5cache.json`.
/// A leftover `.part` is hashed like any file (and thus swept by the deletion
/// pass), as upstream.
fn compute_photo_hashes(root: &Path) -> io::Result<BTreeMap<String, String>> {
    let cache_file = root.join(MD5_CACHE_NAME);
    let cache: HashMap<String, CacheEntry> = match std::fs::read_to_string(&cache_file) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("get-photo-hashes: ignoring unreadable cache: {e}");
            HashMap::new()
        }),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                tracing::warn!("get-photo-hashes: ignoring unreadable cache: {e}");
            }
            HashMap::new()
        }
    };

    let mut result = BTreeMap::new();
    let mut next_cache = BTreeMap::new();
    let mut dirty = false;
    for file in walk_files(root)? {
        let Some(key) = key_of(root, &file) else { continue };
        if is_cache_file(base_name(&key)) {
            continue;
        }
        let hashed = std::fs::metadata(&file).and_then(|meta| {
            let (size, mtime) = (meta.len(), mtime_ms(&meta)?);
            let md5 = if let Some(hit) = cache.get(&key).filter(|hit| hit.matches(size, mtime)) {
                hit.md5.clone()
            } else {
                dirty = true;
                md5_file(&file)?
            };
            Ok(CacheEntry {
                size,
                mtime_ms: mtime,
                md5,
            })
        });
        match hashed {
            Ok(entry) => {
                result.insert(key.clone(), entry.md5.clone());
                next_cache.insert(key, entry);
            }
            Err(e) => tracing::error!("get-photo-hashes: failed to hash {}: {e}", file.display()),
        }
    }
    dirty |= cache.len() != next_cache.len();

    if dirty {
        let written = serde_json::to_vec(&next_cache)
            .map_err(io::Error::other)
            .and_then(|json| crate::fs::write_atomic_blocking(&cache_file, &json));
        if let Err(e) = written {
            tracing::error!("get-photo-hashes: failed to write cache: {e}");
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const MAP_A: &[u8] = b"map-a-bytes";
    const MAP_B: &[u8] = b"map-b-bytes";

    fn row(path: &str, bytes: &[u8]) -> Value {
        json!({ "filePath": path, "md5": md5_hex(bytes) })
    }

    async fn mount_catalog(server: &MockServer, rows: &Value) {
        Mock::given(method("GET"))
            .and(path("/images.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(rows))
            .mount(server)
            .await;
    }

    async fn mount_file(server: &MockServer, file: &str, body: &[u8]) {
        Mock::given(method("GET"))
            .and(path(format!("/{file}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(server)
            .await;
    }

    fn syncer(server: &MockServer, root: &Path) -> PhotoSync {
        PhotoSync::new(reqwest::Client::new(), server.uri(), root.to_path_buf())
    }

    fn standard_catalog() -> Value {
        json!([row("maps/C/R/A.png", MAP_A), row("maps/C/R/B.png", MAP_B)])
    }

    async fn requests_for(server: &MockServer, needle: &str) -> usize {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().contains(needle))
            .count()
    }

    fn report_ok(downloaded: usize, failed: usize, deleted: usize) -> SyncReport {
        SyncReport::Ok {
            downloaded,
            failed,
            deleted,
        }
    }

    #[test]
    fn parses_catalog_rows_like_upstream() {
        let ok = parse_catalog_entry(&json!({"filePath": "maps/A/B/C.png", "md5": "m"}));
        assert_eq!(
            ok,
            Some(CatalogEntry {
                key: "A/B/C.png".into(),
                url: "maps/A/B/C.png".into(),
                md5: "m".into()
            })
        );
        let win = parse_catalog_entry(&json!({"filePath": "maps\\A\\B\\C.png", "md5": "m"})).unwrap();
        assert_eq!(win.key, "A/B/C.png");
        assert_eq!(win.url, "maps\\A\\B\\C.png");
        assert_eq!(
            parse_catalog_entry(&json!({"filePath": "other/A.png", "md5": "m"})),
            None
        );
        assert_eq!(parse_catalog_entry(&json!({"filePath": "maps/A.png"})), None);
        assert_eq!(parse_catalog_entry(&json!({"filePath": "maps/", "md5": "m"})), None);
        assert_eq!(parse_catalog_entry(&Value::Null), None);
        assert_eq!(normalize_photo_key("\\A\\B.png"), "A/B.png");
    }

    #[test]
    fn progress_and_report_serialise_camel_case() {
        assert_eq!(
            serde_json::to_value(SyncProgress::Updating {
                name: "A.png".into(),
                done: 1,
                total: 2
            })
            .unwrap(),
            json!({"kind": "updating", "name": "A.png", "done": 1, "total": 2})
        );
        assert_eq!(
            serde_json::to_value(SyncProgress::CheckingCatalog).unwrap(),
            json!({"kind": "checkingCatalog"})
        );
        assert_eq!(
            serde_json::to_value(report_ok(1, 2, 3)).unwrap(),
            json!({"status": "ok", "downloaded": 1, "failed": 2, "deleted": 3})
        );
        assert_eq!(
            serde_json::to_value(SyncReport::Failed {
                error: SyncError::EmptyCatalog
            })
            .unwrap(),
            json!({"status": "failed", "error": {"kind": "emptyCatalog"}})
        );
        assert_eq!(
            serde_json::to_value(SyncReport::Failed {
                error: SyncError::Network("x".into())
            })
            .unwrap(),
            json!({"status": "failed", "error": {"kind": "network", "message": "x"}})
        );
    }

    #[tokio::test]
    async fn first_sync_downloads_everything_then_later_syncs_use_the_md5_cache() {
        let server = MockServer::start().await;
        mount_catalog(&server, &standard_catalog()).await;
        mount_file(&server, "maps/C/R/A.png", MAP_A).await;
        mount_file(&server, "maps/C/R/B.png", MAP_B).await;
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo");
        let sync = syncer(&server, &photo);

        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let report = sync.run(move |p| sink.lock().unwrap().push(p)).await;
        assert_eq!(report, report_ok(2, 0, 0));
        assert_eq!(std::fs::read(photo.join("C/R/A.png")).unwrap(), MAP_A);
        assert_eq!(std::fs::read(photo.join("C/R/B.png")).unwrap(), MAP_B);
        assert!(!photo.join("C/R/A.png.part").exists());
        {
            let events = events.lock().unwrap();
            assert_eq!(events.first(), Some(&SyncProgress::CheckingCatalog));
            assert_eq!(events.last(), Some(&SyncProgress::Finished));
            let updates = events
                .iter()
                .filter(|e| matches!(e, SyncProgress::Updating { total: 2, .. }))
                .count();
            assert_eq!(updates, 2);
        }

        // The second run hashes the downloaded files and writes the cache.
        assert_eq!(sync.run(|_| {}).await, report_ok(0, 0, 0));
        let cache_path = photo.join(MD5_CACHE_NAME);
        let cached = std::fs::read_to_string(&cache_path).unwrap();
        assert!(cached.contains("/C/R/A.png") && cached.contains("mtimeMs"));
        // The third run must not touch the cache: it was fully hit.
        let first_write = std::fs::metadata(&cache_path).unwrap().modified().unwrap();
        assert_eq!(sync.run(|_| {}).await, report_ok(0, 0, 0));
        assert_eq!(std::fs::metadata(&cache_path).unwrap().modified().unwrap(), first_write);
        assert_eq!(requests_for(&server, "maps/").await, 2);
    }

    #[test]
    fn cache_hit_trusts_size_and_mtime_not_content() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("C/R/A.png");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, MAP_A).unwrap();
        let first = compute_photo_hashes(dir.path()).unwrap();
        assert_eq!(first["/C/R/A.png"], md5_hex(MAP_A));

        // Forge the cached hash: it is returned as long as size and mtime match,
        // which proves the file was not read again.
        let meta = std::fs::metadata(&file).unwrap();
        let cache_path = dir.path().join(MD5_CACHE_NAME);
        let mut cache: HashMap<String, CacheEntry> =
            serde_json::from_slice(&std::fs::read(&cache_path).unwrap()).unwrap();
        let entry = cache.get_mut("/C/R/A.png").unwrap();
        assert_eq!(entry.size, meta.len());
        assert_eq!(entry.mtime_ms.to_bits(), mtime_ms(&meta).unwrap().to_bits());
        entry.md5 = "f".repeat(32);
        std::fs::write(&cache_path, serde_json::to_vec(&cache).unwrap()).unwrap();
        let second = compute_photo_hashes(dir.path()).unwrap();
        assert_eq!(second["/C/R/A.png"], "f".repeat(32));

        // A changed size invalidates the entry.
        std::fs::write(&file, b"different length").unwrap();
        let third = compute_photo_hashes(dir.path()).unwrap();
        assert_eq!(third["/C/R/A.png"], md5_hex(b"different length"));
    }

    #[tokio::test]
    async fn locally_modified_file_is_downloaded_again() {
        let server = MockServer::start().await;
        mount_catalog(&server, &standard_catalog()).await;
        mount_file(&server, "maps/C/R/A.png", MAP_A).await;
        mount_file(&server, "maps/C/R/B.png", MAP_B).await;
        let dir = tempfile::tempdir().unwrap();
        let sync = syncer(&server, dir.path());
        sync.run(|_| {}).await;

        std::fs::write(dir.path().join("C/R/A.png"), b"tampered content").unwrap();
        assert_eq!(sync.run(|_| {}).await, report_ok(1, 0, 0));
        assert_eq!(std::fs::read(dir.path().join("C/R/A.png")).unwrap(), MAP_A);
    }

    #[tokio::test]
    async fn wrong_server_md5_keeps_the_local_file_and_counts_a_failure() {
        let server = MockServer::start().await;
        mount_catalog(&server, &json!([row("maps/C/R/A.png", MAP_A)])).await;
        mount_file(&server, "maps/C/R/A.png", b"corrupted download").await;
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("C/R/A.png");
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, b"previous version").unwrap();

        assert_eq!(syncer(&server, dir.path()).run(|_| {}).await, report_ok(0, 1, 0));
        assert_eq!(std::fs::read(&local).unwrap(), b"previous version");
        assert!(!dir.path().join("C/R/A.png.part").exists());
    }

    #[tokio::test]
    async fn files_dropped_from_the_catalogue_are_deleted() {
        let server = MockServer::start().await;
        mount_catalog(&server, &json!([row("maps/C/R/A.png", MAP_A)])).await;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("C/R")).unwrap();
        std::fs::write(root.join("C/R/A.png"), MAP_A).unwrap();
        std::fs::write(root.join("C/R/Old.png"), MAP_B).unwrap();
        std::fs::write(root.join("C/R/Stale.png.part"), b"half").unwrap();

        assert_eq!(syncer(&server, root).run(|_| {}).await, report_ok(0, 0, 2));
        assert!(root.join("C/R/A.png").exists());
        assert!(!root.join("C/R/Old.png").exists());
        assert!(!root.join("C/R/Stale.png.part").exists());
        assert_eq!(requests_for(&server, "maps/").await, 0);
    }

    #[tokio::test]
    async fn empty_catalogue_deletes_nothing() {
        for body in [json!([]), json!({"not": "an array"})] {
            let server = MockServer::start().await;
            mount_catalog(&server, &body).await;
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("keep.png"), MAP_A).unwrap();
            let report = syncer(&server, dir.path()).run(|_| {}).await;
            assert_eq!(
                report,
                SyncReport::Failed {
                    error: SyncError::EmptyCatalog
                }
            );
            assert!(dir.path().join("keep.png").exists());
        }
    }

    #[tokio::test]
    async fn unreadable_catalogue_row_disables_deletions() {
        let server = MockServer::start().await;
        mount_catalog(
            &server,
            &json!([row("maps/C/R/A.png", MAP_A), {"filePath": 42}, {"filePath": "maps/x.png"}]),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("C/R")).unwrap();
        std::fs::write(dir.path().join("C/R/A.png"), MAP_A).unwrap();
        std::fs::write(dir.path().join("C/R/Unlisted.png"), MAP_B).unwrap();

        assert_eq!(syncer(&server, dir.path()).run(|_| {}).await, report_ok(0, 0, 0));
        assert!(dir.path().join("C/R/Unlisted.png").exists());
    }

    #[tokio::test]
    async fn network_failure_is_reported_and_progress_still_finishes() {
        let server = MockServer::start().await;
        Mock::given(path("/images.json"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let report = syncer(&server, dir.path())
            .run(move |p| {
                if p == SyncProgress::Finished {
                    flag.store(true, Ordering::SeqCst);
                }
            })
            .await;
        assert!(matches!(
            report,
            SyncReport::Failed {
                error: SyncError::Network(_)
            }
        ));
        assert!(finished.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn catalogue_request_is_cache_busted_and_downloads_carry_md5() {
        let server = MockServer::start().await;
        mount_catalog(&server, &json!([row("maps/C/R/A.png", MAP_A)])).await;
        mount_file(&server, "maps/C/R/A.png", MAP_A).await;
        let dir = tempfile::tempdir().unwrap();
        syncer(&server, dir.path()).run(|_| {}).await;
        let requests = server.received_requests().await.unwrap();
        let catalog = requests.iter().find(|r| r.url.path() == "/images.json").unwrap();
        assert!(
            catalog
                .url
                .query_pairs()
                .any(|(k, v)| k == "t" && v.parse::<u128>().is_ok())
        );
        let image = requests.iter().find(|r| r.url.path() == "/maps/C/R/A.png").unwrap();
        assert!(image.url.query_pairs().any(|(k, v)| k == "md5" && v == md5_hex(MAP_A)));
    }

    #[tokio::test]
    async fn concurrent_runs_share_one_execution() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/images.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!([row("maps/C/R/A.png", MAP_A)]))
                    .set_delay(Duration::from_millis(150)),
            )
            .mount(&server)
            .await;
        mount_file(&server, "maps/C/R/A.png", MAP_A).await;
        let dir = tempfile::tempdir().unwrap();
        let sync = syncer(&server, dir.path());

        let starts = Arc::new(AtomicUsize::new(0));
        let callback = || {
            let starts = Arc::clone(&starts);
            move |p: SyncProgress| {
                if p == SyncProgress::CheckingCatalog {
                    starts.fetch_add(1, Ordering::SeqCst);
                }
            }
        };
        let (a, b, c) = tokio::join!(sync.run(callback()), sync.run(callback()), sync.run(callback()));
        assert_eq!((a, b, c), (report_ok(1, 0, 0), report_ok(1, 0, 0), report_ok(1, 0, 0)));
        assert_eq!(requests_for(&server, "images.json").await, 1);
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        // The slot is released: a later call starts a fresh run.
        sync.run(|_| {}).await;
        assert_eq!(requests_for(&server, "images.json").await, 2);
    }

    #[tokio::test]
    async fn list_map_files_is_sorted_slash_separated_and_skips_housekeeping() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photo");
        assert_eq!(list_map_files(&root).await.unwrap(), Vec::<String>::new());
        assert!(root.is_dir());
        for rel in [
            "B/R/z.png",
            "A/R/b.png",
            "A/R/a.png",
            "A/R/a.png.part",
            ".md5cache.json",
            ".md5cache.json.tmp",
        ] {
            let file = root.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"x").unwrap();
        }
        assert_eq!(
            list_map_files(&root).await.unwrap(),
            ["/A/R/a.png", "/A/R/b.png", "/B/R/z.png"]
        );
    }
}
