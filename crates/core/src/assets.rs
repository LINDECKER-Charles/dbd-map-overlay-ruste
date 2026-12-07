//! URLs of the `dbdimg` custom scheme that serves map images to the webviews.
//!
//! WebView2 (Windows) exposes custom schemes as `http://<scheme>.localhost/`,
//! `WebKit` as `<scheme>://localhost/`; the backend tells the UI which form to use.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

pub const SCHEME: &str = "dbdimg";

/// Image families served by the scheme, each rooted in its own folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageKind {
    /// Synchronised creator maps.
    Photo,
    /// Maps imported by the user.
    Custom,
    /// Gallery thumbnails of both of the above.
    Thumb,
    /// Generated images: lobby custom maps, overlay preview.
    Cache,
}

impl ImageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Custom => "custom",
            Self::Thumb => "thumb",
            Self::Cache => "cache",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "photo" => Some(Self::Photo),
            "custom" => Some(Self::Custom),
            "thumb" => Some(Self::Thumb),
            "cache" => Some(Self::Cache),
            _ => None,
        }
    }
}

/// Origin of the scheme for the running platform.
pub fn scheme_origin(windows_style: bool) -> &'static str {
    if windows_style {
        "http://dbdimg.localhost"
    } else {
        "dbdimg://localhost"
    }
}

/// `origin/kind/<encoded segments>[?v=version]` for a `/Creator/Realm/Map.png` key.
pub fn image_url(origin: &str, kind: ImageKind, key: &str, version: Option<u64>) -> String {
    let mut url = format!("{origin}/{}", kind.as_str());
    for segment in key.split(['/', '\\']).filter(|s| !s.is_empty()) {
        url.push('/');
        encode_component(segment, &mut url);
    }
    if let Some(v) = version {
        let _ = write!(url, "?v={v}");
    }
    url
}

/// Splits a request path (`/photo/Creator/Realm/Map%20One.png`) into its kind
/// and the decoded relative key. Query strings must be stripped beforehand.
pub fn parse_image_path(path: &str) -> Option<(ImageKind, String)> {
    let path = path.trim_start_matches('/');
    let (kind, rest) = path.split_once('/')?;
    let kind = ImageKind::parse(kind)?;
    let key = rest
        .split('/')
        .map(decode_component)
        .collect::<Option<Vec<_>>>()?
        .join("/");
    Some((kind, key))
}

/// `encodeURIComponent`.
fn encode_component(s: &str, out: &mut String) {
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

/// `decodeURIComponent`; `None` on malformed escapes or invalid UTF-8.
pub fn decode_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_encode_each_segment_like_encode_uri_component() {
        assert_eq!(
            image_url(
                scheme_origin(true),
                ImageKind::Photo,
                "/Samoel Colt/Léry's Memorial Institute/Treatment Theatre.png",
                None
            ),
            "http://dbdimg.localhost/photo/Samoel%20Colt/L%C3%A9ry's%20Memorial%20Institute/Treatment%20Theatre.png"
        );
        assert_eq!(
            image_url(scheme_origin(false), ImageKind::Custom, "My #1 map.png", Some(3)),
            "dbdimg://localhost/custom/My%20%231%20map.png?v=3"
        );
    }

    #[test]
    fn paths_round_trip() {
        let key = "Samoel Colt/Léry's Memorial Institute/A%B?.png";
        let url = image_url("", ImageKind::Thumb, key, None);
        assert_eq!(parse_image_path(&url), Some((ImageKind::Thumb, key.to_owned())));
    }

    #[test]
    fn malformed_paths_are_rejected() {
        assert_eq!(parse_image_path("/nope/a.png"), None);
        assert_eq!(parse_image_path("/photo"), None);
        assert_eq!(parse_image_path("/photo/%zz.png"), None);
        assert_eq!(parse_image_path("/photo/%C3.png"), None);
    }
}
