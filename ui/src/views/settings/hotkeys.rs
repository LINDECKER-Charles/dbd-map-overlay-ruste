use dbd_core::hotkeys::{
    HotkeyConflict, MapHotkey, MapHotkeys, SystemAction, accelerator_to_display, canonical_accelerator,
    check_map_hotkey, check_system_hotkey, combo_from_key_event, is_complete_combo,
};
use dbd_core::ipc::{
    CommandError, DeleteMapHotkeyArgs, HotkeyIssue, HotkeysView, MapHotkeyView, ResetSystemHotkeyArgs,
    SaveMapHotkeyArgs, SaveSystemHotkeyArgs, SystemHotkeyView, ToggleArgs, cmd,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;

use crate::actions::toast;
use crate::components::{Dialog, KeyCombo, Note, NoteKind};
use crate::i18n::{Strings, t, t_untracked};
use crate::icons::{I, icon};
use crate::ipc::invoke_with;
use crate::state::{ToastKind, store};

/// What the capture dialog edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    System(SystemAction),
    NewMap,
}

fn issue_text(issue: &HotkeyIssue, t: &Strings) -> String {
    match issue {
        HotkeyIssue::Invalid => t.hk_issue_invalid.to_owned(),
        HotkeyIssue::Unavailable => t.hk_issue_unavailable.to_owned(),
        HotkeyIssue::Shadowed { action } => (t.hk_issue_shadowed)((t.hk_action)(*action)),
        HotkeyIssue::Inactive => t.hk_issue_inactive.to_owned(),
    }
}

fn conflict_text(conflict: &HotkeyConflict, t: &Strings) -> String {
    match conflict {
        HotkeyConflict::SystemAction { display, action } => (t.hk_conflict_system)(display, (t.hk_action)(*action)),
        HotkeyConflict::MapHotkey { display } => (t.hk_conflict_map)(display),
    }
}

fn error_text(error: &CommandError, t: &Strings) -> String {
    match error {
        CommandError::HotkeyConflict { conflict } => conflict_text(conflict, t),
        CommandError::HotkeyInvalid { accelerator } => (t.hk_invalid)(&accelerator_to_display(accelerator)),
        _ => t.hk_failed.to_owned(),
    }
}

/// Layout-aware key name for an accelerator. Letters follow the active layout
/// (`key`), as the OS hotkey does; digits and punctuation come from the
/// physical key (`code`), so AZERTY's unshifted `&` still records as `1`.
fn key_from_event(ev: &web_sys::KeyboardEvent) -> String {
    let key = ev.key();
    let code = ev.code();
    if key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic()) {
        return key.to_ascii_uppercase();
    }
    if let Some(letter) = code.strip_prefix("Key") {
        return letter.to_owned();
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        return digit.to_owned();
    }
    if let Some(rest) = code.strip_prefix("Numpad") {
        let named = match rest {
            "Add" => "numadd",
            "Subtract" => "numsub",
            "Multiply" => "nummult",
            "Divide" => "numdiv",
            "Decimal" => "numdec",
            "Enter" => "Enter",
            digit => return format!("num{digit}"),
        };
        return named.to_owned();
    }
    let named = match code.as_str() {
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Backquote" => "`",
        "Space" => "Space",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        _ => return key,
    };
    named.to_owned()
}

fn map_hotkeys(view: &HotkeysView) -> MapHotkeys {
    view.maps
        .iter()
        .map(|m| {
            (
                m.accelerator.clone(),
                MapHotkey {
                    id: m.id.clone(),
                    map_key: m.map_key.clone(),
                },
            )
        })
        .collect()
}

fn suspend(on: bool) {
    spawn_local(async move {
        let _ = invoke_with::<_, IgnoredAny>(cmd::SUSPEND_HOTKEYS, &ToggleArgs { on }).await;
    });
}

#[component]
pub fn Hotkeys() -> impl IntoView {
    let store = store();
    let target = RwSignal::new(None::<Target>);
    #[cfg(debug_assertions)]
    match crate::route::hash_param("open").as_deref() {
        Some("hotkey") => target.set(Some(Target::System(SystemAction::ToggleMap))),
        Some("newhotkey") => target.set(Some(Target::NewMap)),
        _ => {}
    }
    let system = Memo::new(move |_| store.hotkeys.with(|h| h.system.clone()));
    let maps = Memo::new(move |_| store.hotkeys.with(|h| h.maps.clone()));

    view! {
        <div class="reglages">
            <section class="reglages__groupe" aria-labelledby="hk-app">
                <div>
                    <h2 class="reglages__titre" id="hk-app">{move || t().hk_app_title}</h2>
                    <p class="champ__aide">{move || t().hk_app_help}</p>
                </div>
                <table class="tableau">
                    <thead>
                        <tr>
                            <th scope="col">{move || t().hk_col_action}</th>
                            <th scope="col">{move || t().hk_col_keys}</th>
                            <th scope="col"><span class="sr-only">{move || t().hk_change}</span></th>
                        </tr>
                    </thead>
                    <tbody>
                        <For each=move || system.get() key=|row| format!("{row:?}") let:row>
                            <SystemRow row=row on_edit=Callback::new(move |a| target.set(Some(Target::System(a)))) />
                        </For>
                    </tbody>
                </table>
            </section>
            <section class="reglages__groupe" aria-labelledby="hk-maps">
                <div class="panneau__tete">
                    <div>
                        <h2 class="reglages__titre" id="hk-maps">{move || t().hk_maps_title}</h2>
                        <p class="champ__aide">{move || t().hk_maps_help}</p>
                    </div>
                    <button type="button" class="btn btn--secondaire btn--compact" on:click=move |_| target.set(Some(Target::NewMap))>
                        {icon(I::Plus)}
                        {move || t().hk_add}
                    </button>
                </div>
                {move || {
                    if maps.with(Vec::is_empty) {
                        return view! { <p class="t-doux">{move || t().hk_maps_empty}</p> }.into_any();
                    }
                    view! {
                        <table class="tableau">
                            <thead>
                                <tr>
                                    <th scope="col">{move || t().hk_col_keys}</th>
                                    <th scope="col">{move || t().hk_col_map}</th>
                                    <th scope="col"><span class="sr-only">{move || t().delete_confirm}</span></th>
                                </tr>
                            </thead>
                            <tbody>
                                <For each=move || maps.get() key=|row| format!("{row:?}") let:row>
                                    <MapRow row=row />
                                </For>
                            </tbody>
                        </table>
                    }
                    .into_any()
                }}
            </section>
            <CaptureDialog target=target />
        </div>
    }
}

#[component]
fn SystemRow(row: SystemHotkeyView, on_edit: Callback<SystemAction>) -> impl IntoView {
    let action = row.action;
    let display = accelerator_to_display(&row.accelerator);
    let is_default = canonical_accelerator(&row.accelerator) == canonical_accelerator(&row.default_accelerator);
    let default_display = accelerator_to_display(&row.default_accelerator);
    let issue = row.issue.clone();
    let reset = move |_| {
        spawn_local(async move {
            let t = t_untracked();
            match invoke_with::<_, IgnoredAny>(cmd::RESET_SYSTEM_HOTKEY, &ResetSystemHotkeyArgs { action }).await {
                Ok(_) => toast(ToastKind::Success, t.hk_reset_done),
                Err(e) => toast(ToastKind::Error, error_text(&e, t)),
            }
        });
    };
    view! {
        <tr>
            <th scope="row">
                <span>{move || (t().hk_action)(action)}</span>
                {issue.map(|issue| {
                    view! {
                        <span class="tableau__probleme">
                            {icon(I::Warning)}
                            {move || issue_text(&issue, t())}
                        </span>
                    }
                })}
            </th>
            <td><KeyCombo keys=display /></td>
            <td class="tableau__actions">
                <button
                    type="button"
                    class="btn btn--neutre btn--compact"
                    aria-label=move || (t().hk_change_label)((t().hk_action)(action))
                    on:click=move |_| on_edit.run(action)
                >
                    {icon(I::Keyboard)}
                    <span aria-hidden="true">{move || t().hk_change}</span>
                </button>
                <Show when=move || !is_default>
                    <button
                        type="button"
                        class="btn btn--discret btn--compact"
                        aria-label={
                            let default_display = default_display.clone();
                            move || (t().hk_reset_label)(&default_display)
                        }
                        on:click=reset
                    >
                        {icon(I::Refresh)}
                        <span aria-hidden="true">{move || t().hk_reset}</span>
                    </button>
                </Show>
            </td>
        </tr>
    }
}

#[component]
fn MapRow(row: MapHotkeyView) -> impl IntoView {
    let store = store();
    let display = accelerator_to_display(&row.accelerator);
    let map_key = row.map_key.clone();
    // The library may arrive, sync or lose a custom map after this row exists.
    let entry = Memo::new(move |_| store.catalog.with(|c| c.entry_by_key(&map_key).cloned()));
    let id = row.id.clone();
    let delete_label = (t_untracked().hk_delete_label)(&display);
    let remove = move |_| {
        let id = id.clone();
        spawn_local(async move {
            let t = t_untracked();
            match invoke_with::<_, IgnoredAny>(cmd::DELETE_MAP_HOTKEY, &DeleteMapHotkeyArgs { id }).await {
                Ok(_) => toast(ToastKind::Success, t.hk_deleted),
                Err(e) => toast(ToastKind::Error, error_text(&e, t)),
            }
        });
    };
    let missing_key = row.map_key.clone();
    let map_cell = move || match entry.get() {
        Some(e) => view! {
            <span lang="en">{e.base.clone()}</span>
            <span class="t-petit t-doux" lang="en">{format!(" {}, {}", e.realm, e.creator)}</span>
        }
        .into_any(),
        None => view! {
            <span class="tableau__probleme">{icon(I::Warning)} {move || t().hk_unknown_map}</span>
            <span class="t-petit t-doux" lang="en">{format!(" {missing_key}")}</span>
        }
        .into_any(),
    };
    let issue = row.issue.clone();
    view! {
        <tr>
            <td><KeyCombo keys=display /></td>
            <td>
                {map_cell}
                {issue.map(|issue| {
                    view! {
                        <span class="tableau__probleme">{icon(I::Warning)} {move || issue_text(&issue, t())}</span>
                    }
                })}
            </td>
            <td class="tableau__actions">
                <button type="button" class="btn btn--icone btn--discret" aria-label=delete_label on:click=remove>
                    {icon(I::Trash)}
                </button>
            </td>
        </tr>
    }
}

/// Records a key combination. Global hotkeys are suspended while it is open,
/// so pressing an existing combination does not trigger it.
#[component]
fn CaptureDialog(target: RwSignal<Option<Target>>) -> impl IntoView {
    let store = store();
    let combo = RwSignal::new(String::new());
    let focused = RwSignal::new(false);
    let creator = RwSignal::new(String::new());
    let map_path = RwSignal::new(String::new());
    let server_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let open = Signal::derive(move || target.get().is_some());

    Effect::new(move |was_open: Option<bool>| {
        let is_open = open.get();
        if was_open.unwrap_or(false) != is_open {
            suspend(is_open);
        }
        if is_open {
            combo.set(String::new());
            server_error.set(None);
            map_path.set(String::new());
            creator.set(store.gallery_creator.get_untracked());
        }
        is_open
    });
    on_cleanup(move || {
        if open.get_untracked() {
            suspend(false);
        }
    });

    let close = Callback::new(move |()| target.set(None));

    let local_conflict = Memo::new(move |_| {
        let display = combo.get();
        if !is_complete_combo(&display) {
            return None;
        }
        let settings = store.settings.get()?;
        let maps = store.hotkeys.with(map_hotkeys);
        let result = match target.get()? {
            Target::System(action) => check_system_hotkey(&settings, &maps, action, &display),
            Target::NewMap => check_map_hotkey(&settings, &display).and_then(|()| {
                let canonical = canonical_accelerator(&display);
                if maps.keys().any(|k| canonical_accelerator(k) == canonical) {
                    Err(HotkeyConflict::MapHotkey {
                        display: display.clone(),
                    })
                } else {
                    Ok(())
                }
            }),
        };
        result.err()
    });
    let message = move || {
        let t = t();
        let display = combo.get();
        if let Some(error) = server_error.get() {
            return Some(error);
        }
        if let Some(conflict) = local_conflict.get() {
            return Some(conflict_text(&conflict, t));
        }
        (!display.is_empty() && !is_complete_combo(&display)).then(|| t.hk_incomplete.to_owned())
    };
    let can_save = move || {
        let ready = is_complete_combo(&combo.get()) && local_conflict.with(Option::is_none);
        match target.get() {
            Some(Target::NewMap) => ready && !map_path.with(String::is_empty),
            Some(Target::System(_)) => ready,
            None => false,
        }
    };

    let on_key = move |ev: leptos::ev::KeyboardEvent| {
        let plain = !ev.ctrl_key() && !ev.alt_key() && !ev.meta_key() && !ev.shift_key();
        // Tab and Shift+Tab move focus; a bare Escape closes the dialog.
        let tab = ev.key() == "Tab" && !ev.ctrl_key() && !ev.alt_key() && !ev.meta_key();
        if tab || (plain && ev.key() == "Escape") {
            return;
        }
        ev.prevent_default();
        ev.stop_propagation();
        server_error.set(None);
        let key = key_from_event(&ev);
        combo.set(combo_from_key_event(
            ev.ctrl_key(),
            ev.meta_key(),
            ev.alt_key(),
            ev.shift_key(),
            &key,
        ));
    };

    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !can_save() {
            return;
        }
        let Some(target_now) = target.get_untracked() else {
            return;
        };
        let display = combo.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let result = match target_now {
                Target::System(action) => {
                    let args = SaveSystemHotkeyArgs {
                        action,
                        accelerator: canonical_accelerator(&display),
                    };
                    invoke_with::<_, IgnoredAny>(cmd::SAVE_SYSTEM_HOTKEY, &args).await
                }
                Target::NewMap => {
                    let map_key = store
                        .catalog
                        .with_untracked(|c| c.entry_by_path(&map_path.get_untracked()).map(dbd_core::MapEntry::key));
                    let Some(map_key) = map_key else {
                        busy.set(false);
                        return;
                    };
                    let args = SaveMapHotkeyArgs {
                        accelerator: display.clone(),
                        map_key,
                    };
                    invoke_with::<_, IgnoredAny>(cmd::SAVE_MAP_HOTKEY, &args).await
                }
            };
            busy.set(false);
            let t = t_untracked();
            match result {
                Ok(_) => {
                    toast(ToastKind::Success, t.hk_saved);
                    target.set(None);
                }
                Err(e) => server_error.set(Some(error_text(&e, t))),
            }
        });
    };

    let title = move || match target.get() {
        Some(Target::System(action)) => (t().hk_dialog_change)((t().hk_action)(action)),
        _ => t().hk_dialog_new.to_owned(),
    };

    view! {
        <Dialog open=open title=title on_close=close>
            <form class="dialogue__corps" on:submit=save novalidate>
                <div class="champ">
                    <span class="champ__libelle" id="capture-libelle">{move || t().hk_capture_label}</span>
                    <div
                        class="capture"
                        tabindex="0"
                        role="textbox"
                        aria-readonly="true"
                        aria-labelledby="capture-libelle"
                        aria-describedby="capture-aide capture-erreur"
                        aria-invalid=move || message().is_some().to_string()
                        autofocus
                        data-actif=move || focused.get().to_string()
                        on:focus=move |_| focused.set(true)
                        on:blur=move |_| focused.set(false)
                        on:keydown=on_key
                    >
                        {move || {
                            let display = combo.get();
                            if display.is_empty() {
                                let t = t();
                                let hint = if focused.get() { t.hk_capture_focus } else { t.hk_capture_idle };
                                view! { <span class="capture__invite">{hint}</span> }.into_any()
                            } else {
                                view! { <KeyCombo keys=display /> }.into_any()
                            }
                        }}
                    </div>
                    <p class="champ__aide" id="capture-aide">{move || t().hk_capture_help}</p>
                    <p class="champ__erreur" id="capture-erreur" role="alert">
                        {move || message().map(|m| view! { {icon(I::Warning)} <span>{m}</span> })}
                    </p>
                </div>
                <Show when=move || target.get() == Some(Target::NewMap)>
                    <MapPicker creator=creator map_path=map_path />
                </Show>
                <Show when=move || target.get() == Some(Target::NewMap) && !combo.with(String::is_empty) && !can_save() && message().is_none()>
                    <Note kind=NoteKind::Info>
                        <p>{move || t().hk_save_blocked}</p>
                    </Note>
                </Show>
                <div class="dialogue__pied">
                    <button type="button" class="btn btn--neutre" on:click=move |_| close.run(())>
                        {move || t().cancel}
                    </button>
                    <button
                        type="submit"
                        class="btn btn--principal"
                        disabled=move || !can_save() || busy.get()
                        aria-busy=move || busy.get().to_string()
                    >
                        {move || t().hk_save}
                    </button>
                </div>
            </form>
        </Dialog>
    }
}

/// Creator, then map grouped by realm.
#[component]
fn MapPicker(creator: RwSignal<String>, map_path: RwSignal<String>) -> impl IntoView {
    let store = store();
    let creators = Memo::new(move |_| {
        store
            .catalog
            .with(|c| c.creators().into_iter().map(str::to_owned).collect::<Vec<_>>())
    });
    let realms = Memo::new(move |_| {
        let wanted = creator.get();
        store.catalog.with(|c| {
            c.grouped()
                .get(wanted.as_str())
                .map(|realms| {
                    realms
                        .iter()
                        .map(|(realm, entries)| {
                            (
                                (*realm).to_owned(),
                                entries
                                    .iter()
                                    .map(|e| (e.path.clone(), e.base.clone()))
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    view! {
        <div class="reglages__deux">
            <label class="champ">
                <span class="champ__libelle">{move || t().hk_col_creator}</span>
                <select
                    class="liste"
                    prop:value=move || creator.get()
                    on:change=move |ev| {
                        creator.set(event_target_value(&ev));
                        map_path.set(String::new());
                    }
                >
                    <option value="" disabled selected=move || creator.with(String::is_empty)>
                        {move || t().hk_select_creator}
                    </option>
                    <For each=move || creators.get() key=Clone::clone let:name>
                        <option value=name.clone() lang="en">{name.clone()}</option>
                    </For>
                </select>
            </label>
            <label class="champ">
                <span class="champ__libelle">{move || t().hk_map_label}</span>
                <select
                    class="liste"
                    disabled=move || realms.with(Vec::is_empty)
                    prop:value=move || map_path.get()
                    on:change=move |ev| map_path.set(event_target_value(&ev))
                >
                    <option value="" disabled selected=move || map_path.with(String::is_empty)>
                        {move || if realms.with(Vec::is_empty) { t().hk_no_maps } else { t().hk_select_map }}
                    </option>
                    {move || {
                        realms
                            .get()
                            .into_iter()
                            .map(|(realm, maps)| {
                                view! {
                                    <optgroup label=realm lang="en">
                                        {maps
                                            .into_iter()
                                            .map(|(path, name)| view! { <option value=path>{name}</option> })
                                            .collect_view()}
                                    </optgroup>
                                }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
        </div>
    }
}
