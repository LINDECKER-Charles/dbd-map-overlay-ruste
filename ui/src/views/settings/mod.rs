mod detection;
mod general;
mod hotkeys;
mod overlay;
mod streamdeck;

use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::page::PageHeader;
use crate::i18n::{Strings, t};
use crate::route::{Route, SettingsTab, navigate};
use crate::state::store;

fn tab_label(tab: SettingsTab, t: &Strings) -> &'static str {
    match tab {
        SettingsTab::General => t.tab_general,
        SettingsTab::Overlay => t.tab_overlay,
        SettingsTab::Hotkeys => t.tab_hotkeys,
        SettingsTab::Detection => t.tab_detection,
        SettingsTab::StreamDeck => t.tab_streamdeck,
    }
}

fn focus_tab(tab: SettingsTab) {
    let el = document()
        .get_element_by_id(&format!("onglet-{}", tab.slug()))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(el) = el {
        let _ = el.focus();
    }
}

/// Tabs are routes (`#/settings/<tab>`), so each tab can be linked and the
/// back button works; the tablist follows the APG keyboard model.
#[component]
pub fn SettingsView() -> impl IntoView {
    let store = store();
    let current = Memo::new(move |_| match store.route.get() {
        Route::Settings(tab) => tab,
        _ => SettingsTab::General,
    });
    // Only the first snapshot matters here: later ones must not rebuild the tab.
    let loaded = Memo::new(move |_| store.settings.with(Option::is_some));
    let on_key = move |ev: leptos::ev::KeyboardEvent| {
        let tabs = SettingsTab::ALL;
        let index = tabs.iter().position(|t| *t == current.get_untracked()).unwrap_or(0);
        let next = match ev.key().as_str() {
            "ArrowRight" => (index + 1) % tabs.len(),
            "ArrowLeft" => (index + tabs.len() - 1) % tabs.len(),
            "Home" => 0,
            "End" => tabs.len() - 1,
            _ => return,
        };
        ev.prevent_default();
        navigate(Route::Settings(tabs[next]));
        focus_tab(tabs[next]);
    };
    let tabs = SettingsTab::ALL
        .into_iter()
        .map(|tab| {
            let selected = move || current.get() == tab;
            view! {
                <button
                    type="button"
                    role="tab"
                    class="onglet"
                    id=format!("onglet-{}", tab.slug())
                    aria-controls="reglages-panneau"
                    aria-selected=move || selected().to_string()
                    tabindex=move || if selected() { "0" } else { "-1" }
                    on:click=move |_| navigate(Route::Settings(tab))
                >
                    {move || tab_label(tab, t())}
                </button>
            }
        })
        .collect_view();

    view! {
        <div class="page">
            <PageHeader title=move || t().settings_title intent=move || t().settings_intent />
            <div class="onglets" role="tablist" aria-label=move || t().settings_title on:keydown=on_key>
                {tabs}
            </div>
            <div
                id="reglages-panneau"
                role="tabpanel"
                aria-labelledby=move || format!("onglet-{}", current.get().slug())
            >
                {move || {
                    if !loaded.get() {
                        return view! { <div class="panneau squelette" style="height: 320px" aria-hidden="true"></div> }
                            .into_any();
                    }
                    match current.get() {
                        SettingsTab::General => view! { <general::General /> }.into_any(),
                        SettingsTab::Overlay => view! { <overlay::Overlay /> }.into_any(),
                        SettingsTab::Hotkeys => view! { <hotkeys::Hotkeys /> }.into_any(),
                        SettingsTab::Detection => view! { <detection::Detection /> }.into_any(),
                        SettingsTab::StreamDeck => view! { <streamdeck::StreamDeck /> }.into_any(),
                    }
                }}
            </div>
        </div>
    }
}

/// Reads one field of the settings snapshot.
pub fn setting<T: Clone + Default + Send + Sync + 'static>(read: fn(&dbd_core::Settings) -> T) -> Signal<T> {
    let settings = store().settings;
    Signal::derive(move || settings.with(|s| s.as_ref().map(read).unwrap_or_default()))
}
