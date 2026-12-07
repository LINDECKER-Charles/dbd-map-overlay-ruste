//! The `dbdimg` scheme: serves map images and thumbnails to the webviews from
//! the data directory, confined with `safe_join`.

use std::sync::Arc;

use dbd_core::assets::parse_image_path;
use dbd_services::fs::safe_join;
use tauri::http::{Request, Response, StatusCode, header};

use crate::paths::AppPaths;

/// Answers one scheme request. Any failure is a bare 404: the pages hide
/// broken images, and the path never leaks back.
pub async fn serve(paths: Arc<AppPaths>, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    match resolve(&paths, request.uri().path()) {
        Some(file) => match tokio::fs::read(&file).await {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type(&bytes))
                .header(header::CACHE_CONTROL, "no-cache")
                .body(bytes)
                .unwrap_or_else(|_| not_found()),
            Err(e) => {
                tracing::debug!(error = %e, file = %file.display(), "image not served");
                not_found()
            }
        },
        None => not_found(),
    }
}

fn resolve(paths: &AppPaths, uri_path: &str) -> Option<std::path::PathBuf> {
    let (kind, key) = parse_image_path(uri_path)?;
    let file = safe_join(paths.image_root(kind), &key).ok()?;
    let name = file.file_name()?.to_string_lossy();
    (!name.starts_with(".md5cache.json") && !name.ends_with(".part")).then_some(file)
}

/// From the bytes, not the name: thumbnails and imported maps do not carry
/// their format in their key.
fn content_type(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        Ok(image::ImageFormat::Png) => "image/png",
        _ => "application/octet-stream",
    }
}

fn not_found() -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    #[test]
    fn resolves_inside_the_kind_root_only() {
        let paths = AppPaths::new(Path::new("/data"));
        assert_eq!(
            resolve(&paths, "/photo/Creator/Realm/Map%20One.png"),
            Some(Path::new("/data/photo/Creator/Realm/Map One.png").to_path_buf())
        );
        assert_eq!(resolve(&paths, "/photo/..%2F..%2Fsecret.png"), None);
        assert_eq!(resolve(&paths, "/photo/%2E%2E/x.png"), None);
        assert_eq!(resolve(&paths, "/photo/.md5cache.json"), None);
        assert_eq!(resolve(&paths, "/settings/x"), None);
    }
}
