//! Remote documentation (FAQ, release notes) rendered into the webview: for any
//! markdown, the sanitised HTML carries no script, style, event handler or URL
//! outside `http(s)`, `mailto` and in-page fragments.
#![no_main]

use std::cell::RefCell;

use dbd_services::docs::render_markdown;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use libfuzzer_sys::fuzz_target;

const BASE: &str = "https://raw.githubusercontent.com/owner/repo/main/docs";
const FORBIDDEN_TAGS: [&str; 8] = ["script", "style", "iframe", "object", "embed", "form", "base", "meta"];
const URL_ATTRIBUTES: [&str; 6] = ["href", "src", "cite", "action", "formaction", "poster"];

/// Collects the tags as a browser tokenizes them. The sanitiser keeps no
/// raw-text element, so the tokenizer alone sees what the tree builder would.
#[derive(Default)]
struct Tags(RefCell<Vec<Tag>>);

impl TokenSink for Tags {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        if let Token::TagToken(tag) = token {
            self.0.borrow_mut().push(tag);
        }
        TokenSinkResult::Continue
    }
}

fn is_allowed_url(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    url.starts_with('#')
        || ["http://", "https://", "mailto:"]
            .iter()
            .any(|scheme| url.starts_with(scheme))
}

fuzz_target!(|markdown: &str| {
    let html = render_markdown(markdown, BASE);

    let tokenizer = Tokenizer::new(Tags::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(&html));
    let _ = tokenizer.feed(&input);
    tokenizer.end();

    for tag in tokenizer.sink.0.take() {
        let name = &*tag.name;
        assert!(!FORBIDDEN_TAGS.contains(&name), "<{name}> in {html:?}");
        for attribute in &tag.attrs {
            let attribute_name = &*attribute.name.local;
            assert!(
                attribute_name != "style" && !attribute_name.starts_with("on"),
                "{attribute_name} on <{name}> in {html:?}"
            );
            if URL_ATTRIBUTES.contains(&attribute_name) {
                assert!(
                    is_allowed_url(&attribute.value),
                    "{attribute_name}={:?} in {html:?}",
                    &*attribute.value
                );
            }
        }
    }
});
