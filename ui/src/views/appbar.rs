use dbd_core::MapSource;
use dbd_core::hotkeys::{SystemAction, accelerator_to_display};
use dbd_core::ipc::{DetectionState, KeybindStatus, ModelStatus, PickOrigin, Showing};
use dbd_core::settings::DetectionMode;
use leptos::prelude::*;

use crate::actions::{open_obs, set_detection, toggle_map};
use crate::components::{MapThumb, Switch};
use crate::i18n::{Strings, t};
use crate::icons::{I, icon, icon20};
use crate::route::{Route, SettingsTab};
use crate::state::store;

fn origin_label(origin: PickOrigin, t: &Strings) -> &'static str {
    match origin {
        PickOrigin::User => t.origin_user,
        PickOrigin::Detector => t.origin_detector,
        PickOrigin::Lobby => t.origin_lobby,
        PickOrigin::External => t.origin_external,
    }
}

/// What the overlay shows right now.
fn now_showing() -> impl IntoView {
    let store = store();
    move || {
        let t = t();
        let player = store.player.get();
        let status_suffix = if player.preview {
            format!(" · {}", t.preview_on)
        } else if player.awaiting_game {
            format!(" · {}", t.awaiting_game)
        } else {
            String::new()
        };
        match player.showing {
            Some(Showing::Map { entry, origin }) => view! {
                <div class="en-cours">
                    <div class="en-cours__vignette">
                        <MapThumb entry=entry.clone() />
                    </div>
                    <div class="en-cours__texte">
                        <p class="en-cours__statut">{format!("{} · {}{status_suffix}", t.now_label, origin_label(origin, t))}</p>
                        <p class="en-cours__nom" lang="en" title=entry.base.clone()>{entry.base.clone()}</p>
                        {if entry.source == MapSource::Custom {
                            view! { <p class="en-cours__lieu">{t.nav_custom}</p> }.into_any()
                        } else {
                            view! { <p class="en-cours__lieu" lang="en">{format!("{}, {}", entry.realm, entry.creator)}</p> }.into_any()
                        }}
                    </div>
                </div>
            }
            .into_any(),
            Some(Showing::LobbyCustom) => view! {
                <div class="en-cours">
                    <div class="en-cours__vignette en-cours__vignette--vide">{icon20(I::Lobby)}</div>
                    <div class="en-cours__texte">
                        <p class="en-cours__statut">{format!("{} · {}{status_suffix}", t.now_label, t.origin_lobby)}</p>
                        <p class="en-cours__nom">{t.now_lobby_custom}</p>
                    </div>
                </div>
            }
            .into_any(),
            None => {
                let (title, hint) = if player.can_show_again {
                    (t.now_hidden, t.now_hidden_hint)
                } else {
                    (t.now_none, t.now_none_hint)
                };
                view! {
                    <div class="en-cours en-cours--vide">
                        <div class="en-cours__vignette en-cours__vignette--vide">{icon20(I::Map)}</div>
                        <div class="en-cours__texte">
                            <p class="en-cours__statut">{format!("{}{status_suffix}", t.now_label)}</p>
                            <p class="en-cours__nom">{title}</p>
                            <p class="en-cours__lieu">{hint}</p>
                        </div>
                    </div>
                }
                .into_any()
            }
        }
    }
}

/// `(state for the marker, text)` of the global detection status.
pub fn detection_status(detection: Option<&DetectionState>, detect_key: &str, t: &Strings) -> (&'static str, String) {
    let Some(d) = detection.filter(|d| d.enabled) else {
        return ("off", t.detection_off.to_owned());
    };
    match (&d.model, &d.keybind) {
        (Some(ModelStatus::Error { .. }), _) => ("erreur", t.detection_error.to_owned()),
        (Some(ModelStatus::Downloading { received, total, .. }), _) => {
            let pct = if *total > 0 {
                (received * 100 / total).min(100) as u8
            } else {
                0
            };
            ("occupe", (t.detection_model)(pct))
        }
        (_, Some(KeybindStatus::Scanning)) => ("occupe", t.detection_scanning.to_owned()),
        _ if d.mode == DetectionMode::Keybind => ("actif", (t.detection_waiting_key)(detect_key)),
        _ => ("actif", t.detection_idle.to_owned()),
    }
}

fn detection_control() -> impl IntoView {
    let store = store();
    let enabled = Signal::derive(move || store.settings.with(|s| s.as_ref().is_some_and(|s| s.map_detection)));
    let status = Memo::new(move |_| {
        let key = store
            .settings
            .with(|s| {
                s.as_ref()
                    .map(|s| accelerator_to_display(s.accelerator(SystemAction::DetectMap)))
            })
            .unwrap_or_default();
        store.detection.with(|d| detection_status(d.as_ref(), &key, t()))
    });
    view! {
        <div class="detection">
            <Switch
                compact=true
                label=move || t().detection_switch
                checked=enabled
                on_change=Callback::new(set_detection)
            />
            <a
                class="detection__etat"
                href=Route::Settings(SettingsTab::Detection).href()
                data-etat=move || status.get().0
                title=move || t().detection_status_hint
            >
                <span class="detection__voyant" aria-hidden="true"></span>
                <span class="detection__etat-texte">{move || status.get().1}</span>
                <span class="sr-only">{move || format!(" ({})", t().detection_status_hint)}</span>
            </a>
        </div>
    }
}

fn overlay_buttons() -> impl IntoView {
    let store = store();
    let showing = Memo::new(move |_| store.player.with(|p| p.showing.is_some()));
    let can_show = Memo::new(move |_| store.player.with(|p| p.can_show_again));
    view! {
        <button
            type="button"
            class="btn btn--neutre btn--compact btn--avec-libelle"
            title=move || t().obs_hint
            aria-label=move || t().obs_hint
            on:click=move |_| open_obs()
        >
            {icon(I::Broadcast)}
            <span class="barre__libelle" aria-hidden="true">{move || t().obs}</span>
        </button>
        {move || {
            if showing.get() {
                view! {
                    <button
                        type="button"
                        class="btn btn--secondaire btn--compact btn--avec-libelle"
                        title=move || t().hide_hint
                        aria-label=move || t().hide_hint
                        on:click=move |_| toggle_map(false)
                    >
                        {icon(I::EyeOff)}
                        <span class="barre__libelle" aria-hidden="true">{move || t().hide_map}</span>
                    </button>
                }
                .into_any()
            } else {
                view! {
                    <button
                        type="button"
                        class="btn btn--secondaire btn--compact btn--avec-libelle"
                        title=move || if can_show.get() { t().show_hint } else { t().show_unavailable }
                        aria-label=move || if can_show.get() { t().show_hint } else { t().show_unavailable }
                        disabled=move || !can_show.get()
                        on:click=move |_| toggle_map(true)
                    >
                        {icon(I::Eye)}
                        <span class="barre__libelle" aria-hidden="true">{move || t().show_map}</span>
                    </button>
                }
                .into_any()
            }
        }}
    }
}

#[component]
pub fn AppBar() -> impl IntoView {
    view! {
        <header class="barre">
            {now_showing()}
            <div class="barre__actions">{detection_control()} {overlay_buttons()}</div>
        </header>
    }
}
