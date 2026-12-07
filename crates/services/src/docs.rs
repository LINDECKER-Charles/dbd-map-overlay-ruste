//! In-app documents (FAQ, changelog, credits, privacy): Markdown fetched from
//! GitHub `master` at runtime, rendered and sanitised here so the UI can inject
//! the result as-is.
//!
//! Reference behaviour: `docs/upstream/shell.md` §7.3, `docs/upstream/ui.md` §6.6.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ammonia::{Builder, Url, UrlRelative};
use pulldown_cmark::{Options, Parser, html};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

pub const DOCS_BASE: &str = "https://raw.githubusercontent.com/LucaFontanot/dbd-map-overlay/master";
const CACHE_TTL: Duration = Duration::from_mins(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocName {
    Faq,
    Changelog,
    Credits,
    Privacy,
}

impl DocName {
    /// File name under the docs base URL, already percent-encoded.
    pub const fn file(self) -> &'static str {
        match self {
            Self::Faq => "FAQ.md",
            Self::Changelog => "CHANGELOG.md",
            Self::Credits => "CREDITS.md",
            Self::Privacy => "TERMS%20AND%20PRIVACY.md",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DocsError {
    #[error("cannot fetch {file}: {source}")]
    Fetch {
        file: &'static str,
        #[source]
        source: reqwest::Error,
    },
}

#[derive(Debug)]
pub struct Docs {
    http: reqwest::Client,
    base: String,
    cache: Mutex<HashMap<DocName, (String, Instant)>>,
}

impl Docs {
    pub fn new(http: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_owned(),
            cache: Mutex::default(),
        }
    }

    /// Sanitised HTML of a document. Served from memory for 10 minutes; network
    /// errors are propagated even when a stale copy exists, as upstream.
    pub async fn get(&self, name: DocName) -> Result<String, DocsError> {
        if let Some((html, at)) = self.lock().get(&name)
            && at.elapsed() < CACHE_TTL
        {
            return Ok(html.clone());
        }
        let fetch = |source| DocsError::Fetch {
            file: name.file(),
            source,
        };
        let markdown = self
            .http
            .get(format!("{}/{}", self.base, name.file()))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(fetch)?
            .text()
            .await
            .map_err(fetch)?;
        let html = render_markdown(&markdown, &self.base);
        self.lock().insert(name, (html.clone(), Instant::now()));
        Ok(html)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<DocName, (String, Instant)>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Markdown (GFM subset) to sanitised HTML. Output never carries `style`,
/// scripts, event handlers or non-`http(s)`/`mailto` URLs; links open in a new
/// window with `rel="noopener noreferrer"`; relative URLs (images of a GitHub
/// markdown file) resolve against `base`; `#fragment` links stay untouched.
pub fn render_markdown(markdown: &str, base: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut raw = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut raw, Parser::new_ext(markdown, options));
    sanitizer(base).clean(&raw).to_string()
}

/// Resolves relative URLs on a base, leaving in-page `#fragment` links alone.
struct BaseResolver(Url);

impl ammonia::UrlRelativeEvaluate<'_> for BaseResolver {
    fn evaluate<'url>(&self, url: &'url str) -> Option<Cow<'url, str>> {
        if url.starts_with('#') {
            return Some(Cow::Borrowed(url));
        }
        self.0.join(url).ok().map(|joined| Cow::Owned(joined.into()))
    }
}

fn sanitizer(base: &str) -> Builder<'static> {
    let relative = match Url::parse(&format!("{}/", base.trim_end_matches('/'))) {
        Ok(base) => UrlRelative::Custom(Box::new(BaseResolver(base))),
        Err(_) => UrlRelative::Deny,
    };
    let mut builder = Builder::default();
    builder
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .url_relative(relative)
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        // Task-list checkboxes and footnote markup (`class`, `id` on the definition).
        .add_tags(["input"])
        .add_tag_attributes("input", ["type", "checked", "disabled"])
        .add_tag_attributes("div", ["id"])
        .add_generic_attributes(["class"]);
    builder
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const BASE: &str = "https://raw.example.test/repo/master";

    fn render(md: &str) -> String {
        render_markdown(md, BASE)
    }

    #[test]
    fn renders_gfm_features() {
        let html = render(
            "# Title\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~gone~~\n\n- [x] done\n- [ ] todo\n\nNote[^1].\n\n[^1]: The note.\n",
        );
        for expected in ["<h1>Title</h1>", "<table>", "<td>1</td>", "<del>gone</del>", "footnote"] {
            assert!(html.contains(expected), "missing {expected} in {html}");
        }
        assert!(html.contains("checked") && html.contains("type=\"checkbox\""), "{html}");
        assert!(html.contains("The note."));
    }

    #[test]
    fn external_links_open_in_a_new_window_without_opener() {
        let html = render("[site](https://example.com/page) and <a href=\"https://x.test\" target=\"_self\">raw</a>");
        assert!(html.contains(r#"href="https://example.com/page""#));
        assert_eq!(html.matches(r#"target="_blank""#).count(), 2, "{html}");
        assert_eq!(html.matches(r#"rel="noopener noreferrer""#).count(), 2, "{html}");
        assert!(!html.contains("_self"));
    }

    #[test]
    fn relative_urls_are_made_absolute_on_the_base() {
        let html = render("![shot](img/a.png) ![root](/logo.png) [other](docs/X.md) [top](#top)");
        assert!(
            html.contains(r#"src="https://raw.example.test/repo/master/img/a.png""#),
            "{html}"
        );
        assert!(html.contains(r#"src="https://raw.example.test/logo.png""#), "{html}");
        assert!(
            html.contains(r#"href="https://raw.example.test/repo/master/docs/X.md""#),
            "{html}"
        );
        assert!(html.contains("href=\"#top\""), "{html}");
    }

    #[test]
    fn hostile_markup_is_neutralised() {
        let html = render(
            "<script>alert(1)</script>\n\n\
             <img src=\"x\" onerror=\"alert(2)\">\n\n\
             [js](javascript:alert(3)) [data](data:text/html;base64,AAAA) [vb](vbscript:x)\n\n\
             <p style=\"position:fixed\" onclick=\"alert(4)\">plain</p>\n\n\
             <iframe src=\"https://evil.test\"></iframe><style>body{display:none}</style>\n\n\
             ![i](javascript:alert(5)) [ok](mailto:me@example.com)",
        );
        for forbidden in [
            "<script",
            "alert(1)",
            "onerror",
            "javascript:",
            "data:",
            "vbscript",
            "style",
            "onclick",
            "iframe",
        ] {
            assert!(!html.contains(forbidden), "{forbidden} survived in {html}");
        }
        assert!(html.contains("plain"));
        assert!(html.contains(r#"href="mailto:me@example.com""#), "{html}");
    }

    #[test]
    fn unparseable_base_drops_relative_urls() {
        let html = render_markdown("![a](img/a.png)", "not a url");
        assert!(!html.contains("img/a.png"), "{html}");
    }

    #[test]
    fn doc_names_map_to_upstream_files() {
        assert_eq!(DocName::Privacy.file(), "TERMS%20AND%20PRIVACY.md");
        assert_eq!(DocName::Faq.file(), "FAQ.md");
        assert_eq!(DocName::Changelog.file(), "CHANGELOG.md");
        assert_eq!(DocName::Credits.file(), "CREDITS.md");
        assert_eq!(
            serde_json::from_str::<DocName>("\"privacy\"").unwrap(),
            DocName::Privacy
        );
        assert!(serde_json::from_str::<DocName>("\"other\"").is_err());
    }

    async fn serve(server: &MockServer, file: &str, body: &str) {
        Mock::given(method("GET"))
            .and(path(format!("/{file}")))
            .respond_with(ResponseTemplate::new(200).set_body_string(body.to_owned()))
            .mount(server)
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn cache_expires_after_ten_minutes_and_errors_do_not_fall_back() {
        let server = MockServer::start().await;
        serve(&server, "FAQ.md", "# One").await;
        let docs = Docs::new(reqwest::Client::new(), server.uri());

        assert!(docs.get(DocName::Faq).await.unwrap().contains("<h1>One</h1>"));
        server.reset().await;
        serve(&server, "FAQ.md", "# Two").await;

        tokio::time::advance(Duration::from_mins(9)).await;
        assert!(
            docs.get(DocName::Faq).await.unwrap().contains("One"),
            "cache must still serve"
        );

        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(
            docs.get(DocName::Faq).await.unwrap().contains("Two"),
            "cache must have expired"
        );

        // Expired entry + network error: the error wins over the stale copy.
        server.reset().await;
        tokio::time::advance(CACHE_TTL).await;
        let err = docs.get(DocName::Faq).await.unwrap_err();
        assert!(err.to_string().contains("FAQ.md"), "{err}");
    }

    #[tokio::test]
    async fn privacy_is_fetched_from_its_encoded_file_name() {
        let server = MockServer::start().await;
        serve(&server, "TERMS%20AND%20PRIVACY.md", "Hello **world**").await;
        let docs = Docs::new(reqwest::Client::new(), format!("{}/", server.uri()));
        assert_eq!(
            docs.get(DocName::Privacy).await.unwrap().trim(),
            "<p>Hello <strong>world</strong></p>"
        );
    }
}
