//! Confinement of untrusted relative paths and atomic file writes.

use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
#[error("path {rel:?} escapes {root}")]
pub struct PathEscape {
    pub rel: String,
    pub root: String,
}

/// Resolves an untrusted relative path (`/Creator/Realm/Map.png`,
/// `\Creator\Realm\Map.png`) under `root`, lexically and component by component.
///
/// Leading separators are dropped (keys are rooted at `root`), `.` is ignored,
/// and the path is refused if it contains NUL, a parent (`..`), a drive or root
/// prefix after normalisation, or is empty. Unlike upstream's
/// `relative().startsWith('..')`, a file named `..foo` is accepted.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, PathEscape> {
    let escape = || PathEscape {
        rel: rel.chars().take(200).collect(),
        root: root.display().to_string(),
    };
    if rel.contains('\0') {
        return Err(escape());
    }
    let normalised = rel.replace('\\', "/");
    let mut out = root.to_path_buf();
    let mut depth = 0usize;
    for segment in normalised.split('/').filter(|s| !s.is_empty()) {
        // Each segment must be a single plain component on this platform
        // (rejects `C:`, `..`, and on Windows reserved prefixes such as `\\?\`).
        let mut components = Path::new(segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(part)), None) => {
                out.push(part);
                depth += 1;
            }
            (Some(Component::CurDir), None) => {}
            _ => return Err(escape()),
        }
    }
    if depth == 0 {
        return Err(escape());
    }
    Ok(out)
}

/// Writes `bytes` to `<target>.tmp` then renames it over `target`, creating
/// parent directories. Readers never observe a half-written file.
pub async fn write_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = with_suffix(target, ".tmp");
    tokio::fs::write(&tmp, bytes).await?;
    if let Err(e) = tokio::fs::rename(&tmp, target).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    Ok(())
}

/// Blocking twin of [`write_atomic`], for shutdown paths without a runtime.
pub fn write_atomic_blocking(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(target, ".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `a/b.png` + `.part` → `a/b.png.part`.
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_rooted_keys_with_either_separator() {
        let root = Path::new("/data/photo");
        let expected = root.join("Creator").join("Realm").join("Map.png");
        assert_eq!(safe_join(root, "/Creator/Realm/Map.png").unwrap(), expected);
        assert_eq!(safe_join(root, "\\Creator\\Realm\\Map.png").unwrap(), expected);
        assert_eq!(safe_join(root, "Creator/./Realm//Map.png").unwrap(), expected);
        assert_eq!(safe_join(root, "..foo.png").unwrap(), root.join("..foo.png"));
    }

    #[test]
    fn refuses_escapes_and_empty_paths() {
        let root = Path::new("/data/photo");
        for bad in ["../x", "a/../../x", "a/..", "", "/", "./", "a\0b", "..\\x"] {
            assert!(safe_join(root, bad).is_err(), "{bad:?} must be refused");
        }
        #[cfg(windows)]
        for bad in ["C:/Windows/x", "C:x", "a/C:/x"] {
            assert!(safe_join(root, bad).is_err(), "{bad:?} must be refused");
        }
        // Separators are normalised first: a UNC-looking key stays under root.
        assert_eq!(
            safe_join(root, "\\\\server\\share\\x").unwrap(),
            root.join("server").join("share").join("x")
        );
    }

    #[tokio::test]
    async fn atomic_write_replaces_and_leaves_no_temp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sub").join("f.json");
        write_atomic(&target, b"one").await.unwrap();
        write_atomic(&target, b"two").await.unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        assert!(!with_suffix(&target, ".tmp").exists());
    }
}
