//! Tauri shell of DBD Map Overlay: windows, commands, events and the services
//! that keep running while the main window is hidden in the tray.

mod commands;
mod ctx;
mod detection;
mod displays;
mod game;
mod hotkeys;
mod images;
mod library;
mod lobby;
mod logs;
mod overlay;
mod paths;
mod player;
mod preview;
mod settings_store;
mod tray;
mod updater;
#[cfg(windows)]
mod win32;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dbd_core::ipc::event;
use serde::Serialize;
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;
use tokio::sync::watch;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::ctx::Ctx;
use crate::logs::{BufferLayer, LogBuffer};
use crate::overlay::{Frame, OVERLAY_LABEL, OverlayHost, Surface};
use crate::paths::AppPaths;

pub const MAIN_LABEL: &str = "main";
const SHOW_MAP_ARG: &str = "show-map=";

pub fn run() {
    let logs = Arc::new(LogBuffer::default());
    init_tracing(Arc::clone(&logs));
    let context = tauri::generate_context!();
    let updater_enabled = updater::configured(context.config());

    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            on_second_instance(app, &argv);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    let Some(ctx) = app.try_state::<Arc<Ctx>>().map(|c| Arc::clone(&c)) else {
                        return;
                    };
                    if let Some(binding) = ctx.hotkeys.binding(shortcut) {
                        tauri::async_runtime::spawn(async move { ctx.on_hotkey(binding) });
                    }
                })
                .build(),
        );
    if updater_enabled {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }

    let app = builder
        .register_asynchronous_uri_scheme_protocol(dbd_core::assets::SCHEME, |ctx, request, responder| {
            let Some(paths) = ctx.app_handle().try_state::<Arc<AppPaths>>().map(|s| Arc::clone(&s)) else {
                responder.respond(
                    tauri::http::Response::builder()
                        .status(503)
                        .body(Vec::new())
                        .unwrap_or_default(),
                );
                return;
            };
            tauri::async_runtime::spawn(async move {
                responder.respond(images::serve(paths, request).await);
            });
        })
        .invoke_handler(tauri::generate_handler![
            overlay_ready,
            overlay_report,
            commands::app_info,
            commands::get_displays,
            commands::startup_state,
            commands::open_external,
            commands::save_debug_log,
            commands::get_settings,
            commands::set_setting,
            commands::get_library,
            commands::sync_maps,
            commands::add_custom_map,
            commands::delete_custom_map,
            commands::player_state,
            commands::show_map,
            commands::toggle_map,
            commands::set_preview,
            commands::set_positioning,
            commands::set_gallery_creator,
            commands::open_obs,
            commands::detection_state,
            commands::set_detection_enabled,
            commands::lobby_state,
            commands::lobby_create,
            commands::lobby_join,
            commands::lobby_set_open,
            commands::lobby_leave,
            commands::lobby_refresh,
            commands::hotkeys_state,
            commands::save_map_hotkey,
            commands::delete_map_hotkey,
            commands::save_system_hotkey,
            commands::reset_system_hotkey,
            commands::suspend_hotkeys,
            commands::get_doc,
            commands::pick_directory,
            commands::create_streamdeck,
            commands::update_state,
            commands::install_update,
        ])
        .setup(move |app| {
            setup(app.handle(), logs)?;
            Ok(())
        })
        .build(context);

    match app {
        Ok(app) => app.run(|app, event| on_run_event(app, &event)),
        Err(e) => {
            tracing::error!(error = %e, "app: cannot start");
            std::process::exit(1);
        }
    }
}

fn setup(app: &AppHandle, logs: Arc<LogBuffer>) -> anyhow::Result<()> {
    let paths = Arc::new(AppPaths::new(&app.path().app_data_dir()?));
    paths.create_dirs()?;
    app.manage(Arc::clone(&paths));
    app.manage(updater::Pending::default());

    let host = Arc::new(OverlayHost::new(app.clone()));
    app.manage(Arc::clone(&host));
    let (ctx, queues) = Ctx::new(app.clone(), paths, Arc::clone(&host), logs)?;
    app.manage(Arc::clone(&ctx));

    create_main_window(app)?;
    host.ensure_overlay()?;
    watch_overlay_moves(app, &ctx);
    if let Err(e) = tray::create(app, &ctx.settings.get()) {
        tracing::warn!(error = %e, "tray: unavailable");
    }

    forward(&ctx, ctx.settings.subscribe(), event::SETTINGS);
    forward(&ctx, ctx.startup.subscribe(), event::STARTUP);
    forward(&ctx, ctx.library.subscribe(), event::LIBRARY);
    forward(&ctx, ctx.player.subscribe(), event::PLAYER);
    forward(&ctx, ctx.detection.subscribe(), event::DETECTION);
    forward(&ctx, ctx.lobby.subscribe(), event::LOBBY);
    forward(&ctx, ctx.hotkeys.subscribe(), event::HOTKEYS);
    forward(&ctx, ctx.update.subscribe(), event::UPDATE);

    let mut settings = ctx.settings.subscribe();
    let watcher = Arc::clone(&ctx);
    tauri::async_runtime::spawn(async move {
        while settings.changed().await.is_ok() {
            let current = settings.borrow_and_update().clone();
            watcher.detection.sync_settings(&current);
        }
    });
    let writer = Arc::clone(&ctx);
    tauri::async_runtime::spawn(async move { writer.settings.run_writer().await });
    let events = Arc::clone(&ctx);
    let mut detector_events = queues.detector;
    tauri::async_runtime::spawn(async move {
        while let Some(e) = detector_events.recv().await {
            events.on_detector_event(e);
        }
    });
    tauri::async_runtime::spawn(Arc::clone(&ctx).run_lobby_sharer(queues.shares));
    tauri::async_runtime::spawn(Arc::clone(&ctx).run_lobby_poller());
    tauri::async_runtime::spawn(Arc::clone(&ctx).follow_game(game::watch()));
    let starter = Arc::clone(&ctx);
    tauri::async_runtime::spawn(async move {
        Arc::clone(&starter).start().await;
        for key in show_map_args(std::env::args()) {
            starter.show_external(&key).await;
        }
        updater::check(starter).await;
    });
    Ok(())
}

fn create_main_window(app: &AppHandle) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::App("index.html".into()))
        .title("DBD Map Overlay")
        .inner_size(1180.0, 760.0)
        .min_inner_size(760.0, 520.0)
        .center()
        // The page handles dropped files itself (custom maps): the native
        // handler would swallow them on Windows.
        .disable_drag_drop_handler()
        .build()?;
    let app = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            let to_tray = app
                .try_state::<Arc<Ctx>>()
                .is_some_and(|ctx| ctx.settings.get().minimize_to_tray);
            if to_tray {
                api.prevent_close();
                if let Some(window) = app.get_webview_window(MAIN_LABEL) {
                    let _ = window.hide();
                }
            } else {
                app.exit(0);
            }
        }
    });
    Ok(())
}

/// Saves the overlay position when the user drags it (draggable mode).
fn watch_overlay_moves(app: &AppHandle, ctx: &Arc<Ctx>) {
    let Some(window) = app.get_webview_window(OVERLAY_LABEL) else {
        return;
    };
    let ctx = Arc::clone(ctx);
    window.on_window_event(move |event| {
        if let WindowEvent::Moved(position) = event {
            let settings = ctx.settings.get();
            if settings.draggable
                && (settings.overlay_x, settings.overlay_y)
                    != (Some(i64::from(position.x)), Some(i64::from(position.y)))
            {
                ctx.settings.update(|s| {
                    s.overlay_x = Some(i64::from(position.x));
                    s.overlay_y = Some(i64::from(position.y));
                });
            }
        }
    });
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn on_second_instance(app: &AppHandle, argv: &[String]) {
    let keys = show_map_args(argv.iter().cloned());
    tracing::info!(count = keys.len(), "app: arguments from a second instance");
    if keys.is_empty() {
        show_main(app);
        return;
    }
    let Some(ctx) = app.try_state::<Arc<Ctx>>().map(|c| Arc::clone(&c)) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        for key in keys {
            ctx.show_external(&key).await;
        }
    });
}

/// `show-map=Creator/Realm/Map.png` arguments (Stream Deck buttons).
fn show_map_args(args: impl Iterator<Item = String>) -> Vec<String> {
    args.skip(1)
        .filter_map(|a| {
            a.strip_prefix(SHOW_MAP_ARG)
                .map(|k| k.trim_matches('"').trim().to_owned())
        })
        .filter(|k| !k.is_empty())
        .collect()
}

fn on_run_event(app: &AppHandle, event: &RunEvent) {
    if let RunEvent::Exit = event {
        if let Some(ctx) = app.try_state::<Arc<Ctx>>() {
            ctx.detection.stop();
            ctx.settings.flush();
        }
        updater::install_on_exit(app);
    }
}

/// Re-emits every change of a backend snapshot to the main window.
fn forward<T>(ctx: &Arc<Ctx>, mut rx: watch::Receiver<T>, name: &'static str)
where
    T: Serialize + Clone + Send + Sync + 'static,
{
    let ctx = Arc::clone(ctx);
    tauri::async_runtime::spawn(async move {
        while rx.changed().await.is_ok() {
            let value = rx.borrow_and_update().clone();
            ctx.emit(name, value);
        }
    });
}

#[tauri::command]
#[expect(clippy::needless_pass_by_value, reason = "Tauri injects state by value")]
fn overlay_ready(kind: Surface, host: State<'_, Arc<OverlayHost>>) -> Frame {
    host.current(kind)
}

/// Lifecycle notes from the overlay pages: a map that never paints is
/// otherwise invisible in the logs.
#[tauri::command]
#[expect(clippy::needless_pass_by_value, reason = "Tauri deserialises arguments by value")]
fn overlay_report(kind: Surface, event: String) {
    match event.as_str() {
        "image-error" => tracing::warn!(?kind, "overlay: image failed to load"),
        "page-loaded" | "image-loaded" => tracing::debug!(?kind, event, "overlay"),
        _ => {}
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn init_tracing(logs: Arc<LogBuffer>) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,dbd_map_overlay_lib=debug"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(BufferLayer(logs))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_map_arguments() {
        let argv = [
            "exe",
            "show-map=\"Me/R1/Map One.png\"",
            "--flag",
            "show-map=",
            "show-map=A/B/C.png",
        ]
        .map(String::from);
        assert_eq!(show_map_args(argv.into_iter()), ["Me/R1/Map One.png", "A/B/C.png"]);
    }
}
