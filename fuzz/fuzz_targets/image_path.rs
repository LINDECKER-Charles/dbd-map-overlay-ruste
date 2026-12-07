//! Requests on the image protocol (`dbdimg://localhost/<kind>/<key>`), which
//! the webview may send with any path: the file served always stays under the
//! image root, and the URL built for a key resolves back to that key.
#![no_main]

use std::path::{Component, Path};

use dbd_core::assets::{image_url, parse_image_path};
use dbd_services::fs::safe_join;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|path: &str| {
    let Some((kind, key)) = parse_image_path(path) else {
        return;
    };

    let root = Path::new("/data/photo");
    if let Ok(file) = safe_join(root, &key) {
        let relative = file
            .strip_prefix(root)
            .unwrap_or_else(|_| panic!("{key:?} resolved outside the root: {file:?}"));
        assert!(
            relative.components().all(|c| matches!(c, Component::Normal(_))),
            "{key:?} resolved to {file:?}"
        );
    }

    let segments: Vec<&str> = key.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let expected = (!segments.is_empty()).then(|| (kind, segments.join("/")));
    let url = image_url("", kind, &key, None);
    assert_eq!(parse_image_path(&url), expected, "{key:?} through {url:?}");
});
