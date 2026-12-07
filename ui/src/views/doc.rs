use dbd_core::ipc::{DocPage, GetDocArgs, cmd};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use super::page::PageHeader;
use crate::actions::{UPSTREAM_URL, open_external};
use crate::components::{Note, NoteKind};
use crate::i18n::{Strings, t};
use crate::icons::{I, icon};
use crate::ipc::invoke_with;
use crate::state::store;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    Loading,
    Ready(String),
    Failed,
}

fn title(page: DocPage, t: &Strings) -> &'static str {
    match page {
        DocPage::Faq => t.nav_faq,
        DocPage::Changelog => t.nav_changelog,
        DocPage::Credits => t.nav_credits,
        DocPage::Privacy => t.nav_privacy,
    }
}

/// Links in the fetched HTML open in the system browser, never in the app.
fn intercept_link(ev: &leptos::ev::MouseEvent) {
    let anchor = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest("a[href]").ok().flatten())
        .and_then(|a| a.dyn_into::<web_sys::HtmlAnchorElement>().ok());
    let Some(anchor) = anchor else { return };
    ev.prevent_default();
    let href = anchor.href();
    if href.starts_with("http://") || href.starts_with("https://") {
        open_external(href);
    }
}

#[component]
pub fn DocView(page: DocPage) -> impl IntoView {
    let state = RwSignal::new(Load::Loading);
    let attempt = RwSignal::new(0u32);
    Effect::new(move |_| {
        attempt.track();
        state.set(Load::Loading);
        spawn_local(async move {
            let result = invoke_with::<_, String>(cmd::GET_DOC, &GetDocArgs { page }).await;
            state.set(result.map_or(Load::Failed, Load::Ready));
        });
    });

    let body = move || {
        match state.get() {
        Load::Loading => view! {
            <div class="doc-squelette" aria-hidden="true">
                {[90, 100, 70, 95, 60, 85].map(|w| view! { <span class="squelette" style=format!("width: {w}%")></span> }).collect_view()}
            </div>
        }
        .into_any(),
        Load::Ready(html) => view! {
            <div
                class="prose"
                inner_html=html
                on:click=move |ev| intercept_link(&ev)
                on:auxclick=move |ev| intercept_link(&ev)
            ></div>
        }
        .into_any(),
        Load::Failed => view! {
            <Note kind=NoteKind::Error title=move || t().doc_error_title alert=true>
                <p>{move || t().doc_error_text}</p>
                <div>
                    <button type="button" class="btn btn--secondaire btn--compact" on:click=move |_| attempt.update(|a| *a += 1)>
                        {icon(I::Refresh)} {move || t().retry}
                    </button>
                </div>
            </Note>
        }
        .into_any(),
    }
    };

    view! {
        <div class="page">
            <PageHeader title=move || title(page, t()) intent=move || t().doc_source />
            <div class="doc" aria-busy=move || (state.get() == Load::Loading).to_string()>
                {(page == DocPage::Credits).then(about)}
                {body}
            </div>
        </div>
    }
}

/// Always present, whatever the fetched page says: the notice, the original
/// project and the map creators.
fn about() -> impl IntoView {
    let store = store();
    let creators = Memo::new(move |_| {
        store.catalog.with(|c| {
            c.creators()
                .into_iter()
                .filter(|c| *c != dbd_core::path::CUSTOM_BUCKET)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    });
    view! {
        <section class="apropos" aria-labelledby="apropos-titre">
            <img class="apropos__logo" src="assets/logo.webp" alt="" width="72" height="72" />
            <div class="apropos__corps">
                <h2 class="t-section" id="apropos-titre">{move || t().about_title}</h2>
                <p class="apropos__mention">{move || t().legal_notice}</p>
                <p>
                    {move || t().about_origin} " "
                    <button type="button" class="lien" on:click=move |_| open_external(UPSTREAM_URL.to_owned())>
                        {move || t().about_source}
                        <span class="sr-only">{move || format!(" ({})", t().opens_in_browser)}</span>
                    </button>
                </p>
                <Show when=move || !creators.with(Vec::is_empty)>
                    <p>{move || t().about_creators}</p>
                    <ul class="apropos__liste" role="list">
                        <For each=move || creators.get() key=Clone::clone let:name>
                            <li class="etiquette" lang="en">{name}</li>
                        </For>
                    </ul>
                </Show>
                <p class="t-petit t-doux">{move || t().about_fonts}</p>
            </div>
        </section>
    }
}
