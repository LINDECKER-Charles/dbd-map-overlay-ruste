use dbd_core::hotkeys::{SystemAction, accelerator_to_display};
use dbd_core::ipc::{LastDetection, ModelStatus, OCR_LANGUAGES, OcrFailure, Platform};
use dbd_core::settings::{DetectionMode, OCR_LANGUAGE_ALL, SettingChange};
use leptos::prelude::*;

use super::setting;
use crate::actions::{VC_REDIST_URL, open_external, set_detection, set_setting};
use crate::components::{KeyCombo, Note, NoteKind, Switch};
use crate::format::{ago, megabytes, now_ms};
use crate::i18n::{Strings, t};
use crate::icons::{I, icon};
use crate::state::store;

#[component]
pub fn Detection() -> impl IntoView {
    let store = store();
    let enabled = setting(|s| s.map_detection);
    let language = setting(|s| s.ocr_language.clone());
    let preferred = setting(|s| s.preferred_creator.clone());
    let mode = setting(|s| s.detection_mode);
    let customs = setting(|s| s.detect_in_customs);
    let endgame = setting(|s| s.endgame_detection);
    let detect_key = setting(|s| accelerator_to_display(s.accelerator(SystemAction::DetectMap)));
    let creators = Memo::new(move |_| {
        store.catalog.with(|c| {
            c.creators()
                .into_iter()
                .filter(|c| *c != dbd_core::path::CUSTOM_BUCKET)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    });

    let mode_card = move |value: DetectionMode, title: fn(&Strings) -> &'static str| {
        let checked = move || mode.get() == value;
        view! {
            <button
                type="button"
                role="radio"
                class="choix__carte"
                aria-checked=move || checked().to_string()
                tabindex=move || if checked() { "0" } else { "-1" }
                on:click=move |_| set_setting(SettingChange::DetectionMode(value))
                on:keydown=move |ev| {
                    if matches!(ev.key().as_str(), "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown") {
                        ev.prevent_default();
                        let other = if value == DetectionMode::Automatic { DetectionMode::Keybind } else { DetectionMode::Automatic };
                        set_setting(SettingChange::DetectionMode(other));
                        if let Some(el) = document().get_element_by_id(match other {
                            DetectionMode::Automatic => "mode-auto",
                            DetectionMode::Keybind => "mode-touche",
                        }) {
                            let _ = wasm_bindgen::JsCast::unchecked_into::<web_sys::HtmlElement>(el).focus();
                        }
                    }
                }
                id=match value {
                    DetectionMode::Automatic => "mode-auto",
                    DetectionMode::Keybind => "mode-touche",
                }
            >
                <span class="choix__puce" aria-hidden="true"></span>
                <span class="choix__titre">{move || title(t())}</span>
                <span class="choix__aide">
                    {match value {
                        DetectionMode::Automatic => view! { {move || t().mode_auto_help} }.into_any(),
                        DetectionMode::Keybind => view! {
                            {move || t().mode_key_help_before} " " <KeyCombo keys=detect_key /> " " {move || t().mode_key_help_after}
                        }
                        .into_any(),
                    }}
                </span>
            </button>
        }
    };

    view! {
        <div class="reglages">
            <Note kind=NoteKind::Info>
                <p>{move || t().det_fullscreen_note}</p>
            </Note>
            <section class="reglages__groupe" aria-labelledby="det-reglages">
                <h2 class="sr-only" id="det-reglages">{move || t().tab_detection}</h2>
                <Switch
                    label=move || t().detection_switch
                    checked=enabled
                    on_change=Callback::new(set_detection)
                />
                <div class="reglages__deux">
                    <label class="champ">
                        <span class="champ__libelle">{move || t().game_lang_label}</span>
                        <select
                            class="liste"
                            aria-describedby="langue-jeu-aide"
                            prop:value=move || language.get()
                            on:change=move |ev| set_setting(SettingChange::OcrLanguage(event_target_value(&ev)))
                        >
                            <option value=OCR_LANGUAGE_ALL selected=move || language.get() == OCR_LANGUAGE_ALL>
                                {move || t().lang_all}
                            </option>
                            {OCR_LANGUAGES
                                .into_iter()
                                .map(|code| {
                                    view! {
                                        <option value=code selected=move || language.get() == code>
                                            {move || (t().ocr_language)(code)}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                        <span class="champ__aide" id="langue-jeu-aide">{move || t().game_lang_help}</span>
                    </label>
                    <label class="champ">
                        <span class="champ__libelle">{move || t().preferred_creator_label}</span>
                        <select
                            class="liste"
                            aria-describedby="createur-pref-aide"
                            prop:value=move || preferred.get()
                            on:change=move |ev| set_setting(SettingChange::PreferredCreator(event_target_value(&ev)))
                        >
                            <option value="" selected=move || preferred.with(String::is_empty)>
                                {move || t().preferred_creator_any}
                            </option>
                            <For each=move || creators.get() key=Clone::clone let:name>
                                <option value=name.clone() lang="en" selected={
                                    let name = name.clone();
                                    move || preferred.with(|p| *p == name)
                                }>
                                    {name.clone()}
                                </option>
                            </For>
                        </select>
                        <span class="champ__aide" id="createur-pref-aide">{move || t().preferred_creator_help}</span>
                    </label>
                </div>
                <div class="champ">
                    <span class="champ__libelle" id="mode-libelle">{move || t().mode_label}</span>
                    <div class="choix" role="radiogroup" aria-labelledby="mode-libelle">
                        {mode_card(DetectionMode::Automatic, |t| t.mode_auto)}
                        {mode_card(DetectionMode::Keybind, |t| t.mode_key)}
                    </div>
                </div>
                <Show when=move || mode.get() == DetectionMode::Keybind && !enabled.get()>
                    <Note kind=NoteKind::Warning title=move || t().key_off_title>
                        <p>{move || t().key_off_text}</p>
                        <div>
                            <button type="button" class="btn btn--secondaire btn--compact" on:click=move |_| set_detection(true)>
                                {move || t().turn_on}
                            </button>
                        </div>
                    </Note>
                </Show>
            </section>
            <section class="reglages__groupe" aria-labelledby="det-options">
                <h2 class="reglages__titre" id="det-options">{move || t().options_title}</h2>
                <Switch
                    label=move || t().customs_label
                    help=move || t().customs_help
                    checked=customs
                    on_change=Callback::new(|on| set_setting(SettingChange::DetectInCustoms(on)))
                />
                <Switch
                    label=move || t().endgame_label
                    help=move || t().endgame_help
                    checked=endgame
                    on_change=Callback::new(|on| set_setting(SettingChange::EndgameDetection(on)))
                />
            </section>
            <section class="reglages__groupe" aria-labelledby="det-modele">
                <h2 class="reglages__titre" id="det-modele">{move || t().model_title}</h2>
                {model_status()}
            </section>
            <section class="reglages__groupe" aria-labelledby="det-derniere">
                <h2 class="reglages__titre" id="det-derniere">{move || t().last_title}</h2>
                {last_detection()}
            </section>
        </div>
    }
}

fn model_status() -> impl IntoView {
    let store = store();
    let windows = Memo::new(move |_| {
        store
            .info
            .with(|i| i.as_ref().is_some_and(|i| i.platform == Platform::Windows))
    });
    move || {
        let t = t();
        match store.detection.with(|d| d.as_ref().and_then(|d| d.model.clone())) {
            Some(ModelStatus::Downloading { received, total, .. }) => {
                let ratio = if total > 0 { received as f64 / total as f64 } else { 0.0 };
                let text = (t.model_downloading)(megabytes(received), megabytes(total));
                view! {
                    <div class="champ" aria-live="polite">
                        <p>{text.clone()}</p>
                        <div
                            class="progression"
                            role="progressbar"
                            aria-valuemin="0"
                            aria-valuemax="100"
                            aria-valuenow=format!("{:.0}", ratio * 100.0)
                            aria-valuetext=text
                        >
                            <div class="progression__barre" style=format!("width: {:.1}%", ratio * 100.0)></div>
                        </div>
                    </div>
                }
                .into_any()
            }
            Some(ModelStatus::Ready) => view! { <p class="etat-ligne">{icon(I::Check)} {t.model_ready}</p> }.into_any(),
            Some(ModelStatus::Error { code, detail, .. }) => {
                let vc = windows.get() && code == OcrFailure::OcrNativeLoadFailed;
                view! {
                    <Note kind=NoteKind::Error title=(t.model_failure)(code)>
                        <p>{(t.model_failure_help)(code)}</p>
                        {vc.then(|| view! {
                            <p>
                                <button type="button" class="lien" on:click=move |_| open_external(VC_REDIST_URL.to_owned())>
                                    {t.model_vc_link}
                                    <span class="sr-only">{format!(" ({})", t.opens_in_browser)}</span>
                                </button>
                            </p>
                        })}
                        <details>
                            <summary>{t.details}</summary>
                            <code>{detail}</code>
                        </details>
                    </Note>
                }
                .into_any()
            }
            None => view! { <p class="t-doux">{t.model_pending}</p> }.into_any(),
        }
    }
}

fn last_detection() -> impl IntoView {
    let store = store();
    let tick = RwSignal::new(now_ms());
    let interval = set_interval_with_handle(move || tick.set(now_ms()), std::time::Duration::from_secs(15)).ok();
    on_cleanup(move || {
        if let Some(handle) = interval {
            handle.clear();
        }
    });
    move || {
        let t = t();
        let Some(LastDetection {
            key,
            path,
            fallback_creator,
            at,
        }) = store.detection.with(|d| d.as_ref().and_then(|d| d.last.clone()))
        else {
            return view! { <p class="t-doux">{t.last_none}</p> }.into_any();
        };
        let entry = path.and_then(|p| store.catalog.with(|c| c.entry_by_path(&p).cloned()));
        let when = ago(at, tick.get(), store.lang.get(), t);
        let (name, place) = match &entry {
            Some(e) => (e.base.clone(), format!("{}, {}", e.realm, e.creator)),
            None => (key.clone(), t.last_unmatched.to_owned()),
        };
        view! {
            <div class="derniere">
                <p class="derniere__nom" lang="en">{name}</p>
                <p class="t-doux">
                    <span lang=entry.is_some().then_some("en")>{place}</span>
                    " · "
                    {when}
                </p>
                {fallback_creator.map(|c| view! { <p class="champ__aide">{(t.last_fallback)(&c)}</p> })}
            </div>
        }
        .into_any()
    }
}
