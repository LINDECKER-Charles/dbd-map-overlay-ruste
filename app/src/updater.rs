//! Auto-update: checked at startup, downloaded in the background, installed
//! on exit or on demand. Inactive until `plugins.updater` (signing public key
//! and endpoint) is configured: the plugin refuses to load without a key.

use std::sync::{Arc, Mutex};

use dbd_core::ipc::{CommandError, UpdateStatus};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::ctx::Ctx;

#[derive(Default)]
pub struct Pending(Mutex<Option<(Update, Vec<u8>)>>);

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pending")
    }
}

/// Whether the configuration carries a signing key.
pub fn configured(config: &tauri::Config) -> bool {
    config
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|k| !k.trim().is_empty())
}

/// Checks for an update and downloads it.
pub async fn check(ctx: Arc<Ctx>) {
    if !configured(ctx.app.config()) {
        return;
    }
    ctx.update.send_replace(UpdateStatus::Checking);
    let status = match download(&ctx).await {
        Ok(Some(version)) => UpdateStatus::Ready { version },
        Ok(None) => UpdateStatus::UpToDate,
        Err(e) => {
            tracing::warn!(error = %e, "updater: failed");
            UpdateStatus::Failed { detail: e.to_string() }
        }
    };
    ctx.update.send_replace(status);
}

async fn download(ctx: &Ctx) -> tauri_plugin_updater::Result<Option<String>> {
    let Some(update) = ctx.app.updater()?.check().await? else {
        return Ok(None);
    };
    let version = update.version.clone();
    tracing::info!(version, "updater: downloading");
    let mut received = 0_u64;
    let bytes = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                let percent = total
                    .filter(|t| *t > 0)
                    .map(|t| u8::try_from(received.saturating_mul(100) / t).unwrap_or(100).min(100));
                ctx.update.send_if_modified(|s| {
                    let next = UpdateStatus::Downloading {
                        version: version.clone(),
                        percent,
                    };
                    let changed = *s != next;
                    *s = next;
                    changed
                });
            },
            || {},
        )
        .await?;
    *lock(&ctx.app.state::<Pending>().0) = Some((update, bytes));
    Ok(Some(version))
}

/// Installs the downloaded update now and restarts.
pub fn install(ctx: &Ctx) -> Result<(), CommandError> {
    let pending = lock(&ctx.app.state::<Pending>().0)
        .take()
        .ok_or(CommandError::NotFound)?;
    install_pending(&ctx.app, pending)?;
    ctx.app.restart();
}

/// Exit path: a downloaded update is installed when the app quits.
pub fn install_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<Pending>() else {
        return;
    };
    if let Some(pending) = lock(&state.0).take()
        && let Err(e) = install_pending(app, pending)
    {
        tracing::error!(error = %e, "updater: install on exit failed");
    }
}

fn install_pending(app: &AppHandle, (update, bytes): (Update, Vec<u8>)) -> Result<(), CommandError> {
    tracing::info!(version = update.version, "updater: installing");
    if let Some(ctx) = app.try_state::<Arc<Ctx>>() {
        ctx.settings.flush();
    }
    update.install(bytes).map_err(CommandError::internal)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
