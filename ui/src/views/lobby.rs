use std::time::Duration;

use dbd_core::hotkeys::{SystemAction, accelerator_to_display};
use dbd_core::ipc::{CommandError, LobbyHealth, LobbyJoinArgs, LobbyOp, LobbyView, ToggleArgs, cmd};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;
use wasm_bindgen_futures::JsFuture;

use super::page::PageHeader;
use crate::actions::toast;
use crate::components::{KeyCombo, Note, NoteKind};
use crate::format::{ago, now_ms};
use crate::i18n::{t, t_untracked};
use crate::icons::{I, icon};
use crate::ipc::{invoke, invoke_with};
use crate::state::{ToastKind, store};

fn error_text(error: &CommandError) -> &'static str {
    let t = t_untracked();
    match error {
        CommandError::InvalidInput { .. } => t.lobby_code_invalid,
        CommandError::LobbyRejected => t.lobby_rejected,
        CommandError::Network { .. } => t.lobby_network,
        CommandError::NotInLobby => t.lobby_not_in,
        _ => t.lobby_failed,
    }
}

/// Runs a lobby command; its error is shown next to the gesture that caused it.
fn run(error: RwSignal<Option<&'static str>>, command: &'static str, args: Option<serde_json::Value>) {
    error.set(None);
    spawn_local(async move {
        let result = match args {
            Some(args) => invoke_with::<_, IgnoredAny>(command, &args).await,
            None => invoke::<IgnoredAny>(command).await,
        };
        if let Err(e) = result {
            error.set(Some(error_text(&e)));
        }
    });
}

fn busy_label(busy: Option<LobbyOp>, op: LobbyOp) -> impl IntoView {
    (busy == Some(op)).then(|| view! { <span class="spinner" aria-hidden="true"></span> })
}

#[component]
pub fn Lobby() -> impl IntoView {
    let store = store();
    let view = Memo::new(move |_| store.lobby.get());
    // Rebuild only when joining or leaving, so focus survives each snapshot.
    let joined = Memo::new(move |_| view.with(|l| l.as_ref().map(|l| l.joined)));
    view! {
        <div class="page">
            <PageHeader title=move || t().lobby_title intent=move || t().lobby_intent />
            {move || match joined.get() {
                Some(true) => view! { <Joined lobby=view /> }.into_any(),
                Some(false) => view! { <NotJoined /> }.into_any(),
                None => view! { <div class="panneau squelette" style="height: 220px" aria-hidden="true"></div> }.into_any(),
            }}
            {poll_hint()}
        </div>
    }
}

fn poll_hint() -> impl IntoView {
    let store = store();
    let key = Signal::derive(move || {
        store
            .settings
            .with(|s| {
                s.as_ref()
                    .map(|s| accelerator_to_display(s.accelerator(SystemAction::CheckLobby)))
            })
            .unwrap_or_default()
    });
    view! {
        <Note kind=NoteKind::Info>
            <p>
                {move || t().lobby_poll_before} " " <KeyCombo keys=key /> " " {move || t().lobby_poll_after}
            </p>
        </Note>
    }
}

#[component]
fn NotJoined() -> impl IntoView {
    let store = store();
    let busy = Memo::new(move |_| store.lobby.with(|l| l.as_ref().and_then(|l| l.busy)));
    let code = RwSignal::new(String::new());
    let reveal = RwSignal::new(false);
    let join_error = RwSignal::new(None::<&'static str>);
    let create_error = RwSignal::new(None::<&'static str>);

    let join = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let digits: String = code.get_untracked().chars().filter(|c| !c.is_whitespace()).collect();
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            join_error.set(Some(t_untracked().lobby_code_invalid));
            return;
        }
        run(
            join_error,
            cmd::LOBBY_JOIN,
            serde_json::to_value(LobbyJoinArgs { code: digits }).ok(),
        );
    };

    view! {
        <div class="lobby-colonnes">
            <form class="panneau" on:submit=join novalidate>
                <h2 class="panneau__titre">{move || t().lobby_join_title}</h2>
                <p class="panneau__sous-titre">{move || t().lobby_join_help}</p>
                <div class="champ">
                    <label class="champ__libelle" for="code-lobby">{move || t().lobby_code_label}</label>
                    <div class="saisie-boite">
                        <input
                            id="code-lobby"
                            class="saisie saisie--code"
                            type=move || if reveal.get() { "text" } else { "password" }
                            inputmode="numeric"
                            autocomplete="off"
                            spellcheck="false"
                            aria-invalid=move || join_error.get().is_some().to_string()
                            aria-describedby="code-lobby-erreur"
                            prop:value=move || code.get()
                            on:input=move |ev| {
                                code.set(event_target_value(&ev));
                                join_error.set(None);
                            }
                        />
                        <span class="saisie-boite__actions">
                            <button
                                type="button"
                                class="btn btn--icone"
                                aria-pressed=move || reveal.get().to_string()
                                aria-label=move || if reveal.get() { t().lobby_code_hide } else { t().lobby_code_show }
                                on:click=move |_| reveal.update(|r| *r = !*r)
                            >
                                {move || if reveal.get() { icon(I::EyeOff).into_any() } else { icon(I::Eye).into_any() }}
                            </button>
                        </span>
                    </div>
                    <p class="champ__erreur" id="code-lobby-erreur" role="alert">
                        {move || join_error.get().map(|e| view! { {icon(I::Warning)} <span>{e}</span> })}
                    </p>
                </div>
                <div class="btn-rangee">
                    <button
                        type="submit"
                        class="btn btn--principal"
                        disabled=move || busy.get().is_some()
                        aria-busy=move || (busy.get() == Some(LobbyOp::Join)).to_string()
                    >
                        {move || busy_label(busy.get(), LobbyOp::Join)}
                        {move || t().lobby_join}
                    </button>
                </div>
            </form>
            <section class="panneau">
                <h2 class="panneau__titre">{move || t().lobby_create_title}</h2>
                <p class="panneau__sous-titre">{move || t().lobby_create_help}</p>
                <div class="btn-rangee">
                    <button
                        type="button"
                        class="btn btn--secondaire"
                        disabled=move || busy.get().is_some()
                        aria-busy=move || (busy.get() == Some(LobbyOp::Create)).to_string()
                        on:click=move |_| run(create_error, cmd::LOBBY_CREATE, None)
                    >
                        {move || busy_label(busy.get(), LobbyOp::Create)}
                        {move || t().lobby_create}
                    </button>
                </div>
                <p class="champ__erreur" role="alert">
                    {move || create_error.get().map(|e| view! { {icon(I::Warning)} <span>{e}</span> })}
                </p>
            </section>
        </div>
    }
}

#[component]
fn Joined(lobby: Memo<Option<LobbyView>>) -> impl IntoView {
    let store = store();
    let get = move || lobby.get().unwrap_or_else(left_lobby);
    let busy = Memo::new(move |_| lobby.with(|l| l.as_ref().and_then(|l| l.busy)));
    let reveal = RwSignal::new(false);
    let error = RwSignal::new(None::<&'static str>);
    let tick = RwSignal::new(now_ms());
    let interval = set_interval_with_handle(move || tick.set(now_ms()), Duration::from_secs(5)).ok();
    on_cleanup(move || {
        if let Some(handle) = interval {
            handle.clear();
        }
    });

    let copy = move |_| {
        let Some(code) = lobby.with_untracked(|l| l.as_ref().and_then(|l| l.code.clone())) else {
            return;
        };
        spawn_local(async move {
            let clipboard = window().navigator().clipboard();
            let copied = JsFuture::from(clipboard.write_text(&code)).await.is_ok();
            let t = t_untracked();
            if copied {
                toast(ToastKind::Success, t.lobby_copied);
            } else {
                toast(ToastKind::Error, t.lobby_copy_failed);
            }
        });
    };
    let health = move || {
        let l = get();
        let t = t();
        match l.health {
            LobbyHealth::Ok => {
                let checked = l
                    .last_poll
                    .map_or_else(|| t.ago_now.to_owned(), |at| ago(at, tick.get(), store.lang.get(), t));
                view! {
                    <span class="lobby-etat__item">{icon(I::Check)} {(t.lobby_connected)(&checked)}</span>
                }
                .into_any()
            }
            LobbyHealth::Unreachable => view! {
                <span class="lobby-etat__item lobby-etat__item--alerte">{icon(I::Warning)} {t.lobby_unreachable}</span>
            }
            .into_any(),
            LobbyHealth::Unknown => view! { <span class="lobby-etat__item">{t.lobby_connecting}</span> }.into_any(),
        }
    };
    let open_state = move || {
        let l = get();
        let t = t();
        if l.open {
            view! { <span class="etiquette">{icon(I::Check)} {t.lobby_open}</span> }.into_any()
        } else {
            view! { <span class="etiquette etiquette--or">{icon(I::Shield)} {t.lobby_closed}</span> }.into_any()
        }
    };
    let masked = move || {
        let code = get().code.unwrap_or_default();
        if reveal.get() {
            code
        } else {
            "•".repeat(code.chars().count().max(6))
        }
    };

    view! {
        <section class="panneau" aria-labelledby="lobby-titre" aria-busy=move || busy.get().is_some().to_string()>
            <div class="panneau__tete">
                <h2 class="panneau__titre" id="lobby-titre">
                    {move || if get().owner { t().lobby_yours } else { t().lobby_joined }}
                </h2>
                {open_state}
            </div>
            <p class="lobby-etat" aria-live="polite">{health}</p>
            <div class="champ">
                <span class="champ__libelle" id="code-actuel-libelle">{move || t().lobby_code_label}</span>
                <div class="lobby-code">
                    <div class="saisie-boite">
                        <output class="saisie saisie--code" aria-labelledby="code-actuel-libelle" style="display:flex;align-items:center">
                            {masked}
                        </output>
                        <span class="saisie-boite__actions">
                            <button
                                type="button"
                                class="btn btn--icone"
                                aria-pressed=move || reveal.get().to_string()
                                aria-label=move || if reveal.get() { t().lobby_code_hide } else { t().lobby_code_show }
                                on:click=move |_| reveal.update(|r| *r = !*r)
                            >
                                {move || if reveal.get() { icon(I::EyeOff).into_any() } else { icon(I::Eye).into_any() }}
                            </button>
                        </span>
                    </div>
                    <button type="button" class="btn btn--neutre" on:click=copy>
                        {icon(I::Copy)} {move || t().lobby_copy}
                    </button>
                </div>
            </div>
            <div class="btn-rangee">
                <button
                    type="button"
                    class="btn btn--secondaire btn--compact"
                    disabled=move || busy.get().is_some()
                    on:click=move |_| run(error, cmd::LOBBY_REFRESH, None)
                >
                    {move || busy_label(busy.get(), LobbyOp::Refresh)}
                    {icon(I::Refresh)}
                    {move || t().lobby_refresh}
                </button>
                <Show when=move || get().owner>
                    <button
                        type="button"
                        class="btn btn--neutre btn--compact"
                        disabled=move || busy.get().is_some()
                        title=move || t().lobby_owner_hint
                        on:click=move |_| {
                            let on = !get().open;
                            run(error, cmd::LOBBY_SET_OPEN, serde_json::to_value(ToggleArgs { on }).ok());
                        }
                    >
                        {move || busy_label(busy.get(), LobbyOp::SetOpen)}
                        {move || if get().open { t().lobby_close } else { t().lobby_reopen }}
                    </button>
                </Show>
                <button
                    type="button"
                    class="btn btn--neutre btn--compact"
                    disabled=move || busy.get().is_some()
                    on:click=move |_| run(error, cmd::LOBBY_LEAVE, None)
                >
                    {move || busy_label(busy.get(), LobbyOp::Leave)}
                    {move || t().lobby_leave}
                </button>
            </div>
            <p class="champ__erreur" role="alert">
                {move || error.get().map(|e| view! { {icon(I::Warning)} <span>{e}</span> })}
            </p>
        </section>
    }
}

/// Placeholder for the instant between leaving and the view switching back.
fn left_lobby() -> LobbyView {
    LobbyView {
        joined: false,
        code: None,
        owner: false,
        open: false,
        busy: None,
        health: LobbyHealth::Unknown,
        last_poll: None,
    }
}
