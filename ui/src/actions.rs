//! Commands shared by several views, with their feedback (toasts, rollback).

use std::time::Duration;

use dbd_core::hotkeys::accelerator_to_display;
use dbd_core::ipc::{CommandError, NotFoundReason, Notice, OpenExternalArgs, ShowMapArgs, ToggleArgs, cmd};
use dbd_core::parse_map_path;
use dbd_core::settings::{SettingChange, Settings};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;

use crate::i18n::t_untracked;
use crate::ipc::{invoke, invoke_with};
use crate::route::{Route, SettingsTab, navigate};
use crate::state::{Toast, ToastAction, ToastKind, store};

pub const CONTRIBUTE_URL: &str = "https://github.com/LucaFontanot/dbd-map-overlay/blob/master/CONTRIBUTE.md";
pub const UPSTREAM_URL: &str = "https://github.com/LucaFontanot/dbd-map-overlay";
pub const VC_REDIST_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
pub const STREAM_CONTROLLER_URL: &str = "https://github.com/StreamController/StreamController";
pub const CLI_DOCS_URL: &str = "https://github.com/LucaFontanot/dbd-map-overlay?tab=readme-ov-file#command-line-usage";

// ---------------------------------------------------------------- toasts

pub fn toast(kind: ToastKind, text: impl Into<String>) {
    push_toast(kind, text.into(), None);
}

pub fn toast_with(kind: ToastKind, text: impl Into<String>, label: &str, action: ToastAction) {
    push_toast(kind, text.into(), Some((label.to_owned(), action)));
}

fn push_toast(kind: ToastKind, text: String, action: Option<(String, ToastAction)>) {
    let store = store();
    let id = store.next_toast.get_value();
    store.next_toast.set_value(id + 1);
    let lasting = action.is_some() || kind == ToastKind::Error;
    store.toasts.update(|toasts| {
        toasts.retain(|t| t.text != text);
        toasts.push(Toast { id, kind, text, action });
        // Three at most: the oldest goes first.
        let excess = toasts.len().saturating_sub(3);
        toasts.drain(..excess);
    });
    let delay = if lasting { 9000 } else { 5000 };
    set_timeout(move || dismiss(id), Duration::from_millis(delay));
}

pub fn dismiss(id: u64) {
    store().toasts.update(|toasts| toasts.retain(|t| t.id != id));
}

pub fn run_toast_action(action: &ToastAction) {
    match action {
        ToastAction::Go(route) => navigate(*route),
        ToastAction::Sync => sync_maps(),
    }
}

// ---------------------------------------------------------------- settings

/// Applies a change locally right away (validated by the core), then asks the
/// backend; a refusal restores the backend's values.
pub fn set_setting(change: SettingChange) {
    spawn_local(async move {
        apply_setting(change).await;
    });
}

/// [`set_setting`], awaited: `true` once the backend has stored the change.
/// For gestures that chain another command on the new value.
pub async fn apply_setting(change: SettingChange) -> bool {
    let store = store();
    let accepted = store
        .settings
        .try_update(|s| s.as_mut().map(|s| s.apply(change.clone()).is_ok()))
        .flatten()
        .unwrap_or(false);
    if !accepted {
        toast(ToastKind::Error, t_untracked().setting_failed);
        return false;
    }
    if let Ok(settings) = invoke_with::<_, Settings>(cmd::SET_SETTING, &change).await {
        store.settings.set(Some(settings));
        return true;
    }
    toast(ToastKind::Error, t_untracked().setting_failed);
    if let Ok(settings) = invoke::<Settings>(cmd::GET_SETTINGS).await {
        store.settings.set(Some(settings));
    }
    false
}

// ---------------------------------------------------------------- player

pub fn show_map(path: String) {
    spawn_local(async move {
        if invoke_with::<_, IgnoredAny>(cmd::SHOW_MAP, &ShowMapArgs { path })
            .await
            .is_err()
        {
            toast(ToastKind::Error, t_untracked().show_failed);
        }
    });
}

pub fn toggle_map(on: bool) {
    spawn_local(async move {
        if invoke_with::<_, IgnoredAny>(cmd::TOGGLE_MAP, &ToggleArgs { on })
            .await
            .is_err()
        {
            toast(ToastKind::Error, t_untracked().toggle_failed);
        }
    });
}

pub fn open_obs() {
    spawn_local(async move {
        if invoke::<IgnoredAny>(cmd::OPEN_OBS).await.is_err() {
            toast(ToastKind::Error, t_untracked().obs_failed);
        }
    });
}

/// Fire-and-forget toggle (preview, positioning, hotkey suspension); failures
/// are logged by the IPC layer.
pub fn send_toggle(command: &'static str, on: bool) {
    spawn_local(async move {
        let _ = invoke_with::<_, IgnoredAny>(command, &ToggleArgs { on }).await;
    });
}

// ---------------------------------------------------------------- detection

/// Turning detection on without a game language opens the language dialog.
pub fn set_detection(on: bool) {
    spawn_local(async move {
        match invoke_with::<_, IgnoredAny>(cmd::SET_DETECTION_ENABLED, &ToggleArgs { on }).await {
            Ok(_) => {}
            Err(CommandError::LanguageRequired) => store().language_dialog.set(true),
            Err(_) => toast(ToastKind::Error, t_untracked().detection_toggle_failed),
        }
    });
}

// ---------------------------------------------------------------- library

pub fn sync_maps() {
    let store = store();
    if store.syncing.get_untracked() {
        return;
    }
    store.syncing.set(true);
    spawn_local(async move {
        let result = invoke::<IgnoredAny>(cmd::SYNC_MAPS).await;
        // The library event normally ends the sync; a failed call ends it here.
        if result.is_err() {
            store.syncing.set(false);
            toast(ToastKind::Warning, t_untracked().notice_sync_failed);
        }
    });
}

// ---------------------------------------------------------------- links

pub fn open_external(url: String) {
    spawn_local(async move {
        if invoke_with::<_, IgnoredAny>(cmd::OPEN_EXTERNAL, &OpenExternalArgs { url })
            .await
            .is_err()
        {
            toast(ToastKind::Error, t_untracked().link_failed);
        }
    });
}

// ---------------------------------------------------------------- notices

fn map_name(path: &str) -> String {
    parse_map_path(path).map_or_else(|| path.to_owned(), |p| p.base)
}

pub fn notice(notice: &Notice) {
    let t = t_untracked();
    match notice {
        Notice::MapDetected { path, fallback_creator } => {
            let name = map_name(path);
            let text = match fallback_creator {
                Some(creator) => (t.notice_detected_fallback)(&name, creator),
                None => (t.notice_detected)(&name),
            };
            toast_with(ToastKind::Info, text, t.notice_pick_other, ToastAction::Go(Route::Maps));
        }
        Notice::DetectedWithoutImage { key } => toast(ToastKind::Warning, (t.notice_no_image)(key)),
        Notice::MatchEnded => toast(ToastKind::Info, t.notice_match_ended),
        Notice::DetectingNow => toast(ToastKind::Info, t.notice_detecting),
        Notice::NothingDetected { reason } => {
            let reason = match reason {
                NotFoundReason::NoMapTitle => t.reason_no_title.to_owned(),
                NotFoundReason::AutoDetectOff => t.reason_auto_off.to_owned(),
                NotFoundReason::GameNotFound => t.reason_game_not_found.to_owned(),
                NotFoundReason::Other { detail } => detail.clone(),
            };
            toast(ToastKind::Warning, (t.notice_nothing)(&reason));
        }
        Notice::HotkeyFailed { accelerator } => toast_with(
            ToastKind::Warning,
            (t.notice_hotkey_failed)(&accelerator_to_display(accelerator)),
            t.notice_edit,
            ToastAction::Go(Route::Settings(SettingsTab::Hotkeys)),
        ),
        Notice::LobbyUnreachable => toast(ToastKind::Warning, t.notice_lobby_unreachable),
        Notice::SyncFailed { offline } => {
            let text = if *offline {
                t.notice_sync_offline
            } else {
                t.notice_sync_failed
            };
            toast_with(ToastKind::Warning, text, t.sync_now, ToastAction::Sync);
        }
    }
}
