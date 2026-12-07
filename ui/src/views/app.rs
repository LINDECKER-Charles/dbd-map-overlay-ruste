use dbd_core::ipc::{OCR_LANGUAGES, StartupState};
use dbd_core::settings::{OCR_LANGUAGE_ALL, SettingChange};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use super::appbar::AppBar;
use super::custom::CustomMaps;
use super::doc::DocView;
use super::lobby::Lobby;
use super::maps::Maps;
use super::nav::Nav;
use super::settings::SettingsView;
use super::startup::Startup;
use super::toasts::Toasts;
use crate::actions::{apply_setting, set_detection, set_setting};
use crate::components::Dialog;
use crate::i18n::t;
use crate::route::{Route, SettingsTab, navigate};
use crate::state::{self, store};

#[component]
pub fn App() -> impl IntoView {
    let store = state::init();
    let section = Memo::new(move |_| store.route.get().section());
    let main = NodeRef::<leptos::html::Main>::new();

    // A new screen starts at its top.
    Effect::new(move |_| {
        store.route.track();
        if let Some(main) = main.get() {
            main.set_scroll_top(0);
        }
    });

    // A file dropped outside the import zone must not navigate the webview
    // away; the zone handles its own events first and marks them.
    let _ = window_event_listener(leptos::ev::dragover, |ev| {
        if !ev.default_prevented() {
            ev.prevent_default();
            if let Some(dt) = ev.data_transfer() {
                dt.set_drop_effect("none");
            }
        }
    });
    let _ = window_event_listener(leptos::ev::drop, |ev| ev.prevent_default());

    let skip = move |ev: leptos::ev::MouseEvent| {
        ev.prevent_default();
        if let Some(main) = main.get() {
            let _ = main.unchecked_ref::<web_sys::HtmlElement>().focus();
        }
    };

    view! {
        <a class="skip-link" href="#contenu" on:click=skip>
            {move || t().skip_to_content}
        </a>
        <div class="app">
            <Nav />
            <AppBar />
            <main id="contenu" class="contenu" tabindex="-1" node_ref=main>
                {move || match section.get() {
                    Route::Maps => view! { <Maps /> }.into_any(),
                    Route::Lobby => view! { <Lobby /> }.into_any(),
                    Route::Custom => view! { <CustomMaps /> }.into_any(),
                    Route::Settings(_) => view! { <SettingsView /> }.into_any(),
                    Route::Doc(page) => view! { <DocView page=page /> }.into_any(),
                }}
            </main>
        </div>
        <LanguageDialog />
        <WelcomeDialog />
        <Toasts />
        <Startup />
    }
}

/// Asked when detection is turned on while the game language is « all ».
#[component]
fn LanguageDialog() -> impl IntoView {
    let store = store();
    #[cfg(debug_assertions)]
    if crate::route::hash_param("open").as_deref() == Some("language") {
        store.language_dialog.set(true);
    }
    let choice = RwSignal::new(String::new());
    Effect::new(move |_| {
        if store.language_dialog.get() {
            let current = store
                .settings
                .with_untracked(|s| s.as_ref().map(|s| s.ocr_language.clone()))
                .filter(|l| l != OCR_LANGUAGE_ALL)
                .unwrap_or_else(|| "eng".to_owned());
            choice.set(current);
        }
    });
    let close = Callback::new(move |()| store.language_dialog.set(false));
    let confirm = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let language = SettingChange::OcrLanguage(choice.get_untracked());
        store.language_dialog.set(false);
        // Detection is enabled only once the language is stored, or the
        // backend would still see `all` and ask again.
        spawn_local(async move {
            if apply_setting(language).await {
                set_detection(true);
            }
        });
    };
    view! {
        <Dialog open=store.language_dialog title=move || t().lang_dialog_title on_close=close>
            <form class="dialogue__corps" on:submit=confirm>
                <p class="dialogue__texte">{move || t().lang_dialog_text}</p>
                <label class="champ">
                    <span class="champ__libelle">{move || t().game_lang_label}</span>
                    <select
                        class="liste"
                        autofocus
                        prop:value=move || choice.get()
                        on:change=move |ev| choice.set(event_target_value(&ev))
                    >
                        {OCR_LANGUAGES
                            .into_iter()
                            .map(|code| {
                                view! {
                                    <option value=code selected=move || choice.with(|c| c == code)>
                                        {move || (t().ocr_language)(code)}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </label>
                <div class="dialogue__pied">
                    <button type="button" class="btn btn--neutre" on:click=move |_| close.run(())>
                        {move || t().cancel}
                    </button>
                    <button type="submit" class="btn btn--principal">
                        {move || t().lang_dialog_confirm}
                    </button>
                </div>
            </form>
        </Dialog>
    }
}

/// First-run guide, shown once the app is ready until it is dismissed.
#[component]
fn WelcomeDialog() -> impl IntoView {
    let store = store();
    let open = Memo::new(move |_| {
        store.startup.with(|s| *s == StartupState::Ready)
            && store.settings.with(|s| s.as_ref().is_some_and(|s| !s.onboarded))
            && !store.language_dialog.get()
    });
    let done = move || set_setting(SettingChange::Onboarded(true));
    view! {
        <Dialog open=open title=move || t().welcome_title on_close=Callback::new(move |()| done())>
            <p class="dialogue__texte">{move || t().welcome_text}</p>
            <ol class="etapes">
                <li>{move || t().welcome_step_map}</li>
                <li>{move || t().welcome_step_overlay}</li>
                <li>{move || t().welcome_step_detection}</li>
            </ol>
            <div class="dialogue__pied">
                <button
                    type="button"
                    class="btn btn--neutre"
                    on:click=move |_| {
                        done();
                        navigate(Route::Settings(SettingsTab::Overlay));
                    }
                >
                    {move || t().welcome_overlay}
                </button>
                <button type="button" class="btn btn--principal" autofocus on:click=move |_| done()>
                    {move || t().welcome_start}
                </button>
            </div>
        </Dialog>
    }
}
