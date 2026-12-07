//! IPC commands of the main window (`dbd_core::ipc::cmd`). All are async so
//! none runs on the main thread: several round-trip through it.

use std::path::PathBuf;
use std::sync::Arc;

use dbd_core::Settings;
use dbd_core::catalog::{MapEntry, MapSource};
use dbd_core::ipc::{
    AppInfo, CUSTOM_NAME_HEADER, CommandError, DeleteCustomMapArgs, DeleteMapHotkeyArgs, DetectionState, DisplayInfo,
    DocPage, GalleryCreatorArgs, GetDocArgs, HotkeysView, Library, LobbyJoinArgs, LobbyView, OpenExternalArgs,
    Platform, PlayerState, ResetSystemHotkeyArgs, SaveDebugLogArgs, SaveMapHotkeyArgs, SaveSystemHotkeyArgs,
    ShowMapArgs, StartupState, StreamDeckArgs, StreamDeckInstall, StreamDeckResult, SyncSummary, ToggleArgs,
    UpdateStatus,
};
use dbd_core::settings::SettingChange;
use dbd_services::docs::DocName;
use dbd_services::streamdeck::{InstallType, StreamDeckRequest};
use indexmap::IndexMap;
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::ctx::Ctx;

type Ctx_<'a> = State<'a, Arc<Ctx>>;
type Res<T> = Result<T, CommandError>;

const MAX_UI_LOG: usize = 2 * 1024 * 1024;
const STREAMDECK_COMMAND: &str = "dbd-map-overlay";

// ---------------------------------------------------------------- app

#[tauri::command]
pub async fn app_info(app: AppHandle) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        platform: if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Linux
        },
        wayland: cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        image_origin: dbd_core::assets::scheme_origin(cfg!(windows)).to_owned(),
    }
}

#[tauri::command]
pub async fn get_displays(app: AppHandle) -> Vec<DisplayInfo> {
    crate::displays::describe(&crate::displays::list(&app))
}

#[tauri::command]
pub async fn startup_state(ctx: Ctx_<'_>) -> Res<StartupState> {
    Ok(ctx.startup.borrow().clone())
}

#[tauri::command]
pub async fn open_external(args: OpenExternalArgs, app: AppHandle) -> Res<()> {
    let url = args.url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
        return Err(CommandError::invalid("url"));
    }
    app.opener().open_url(url, None::<&str>).map_err(CommandError::internal)
}

/// Writes the debug log to the Downloads folder and reveals it.
#[tauri::command]
pub async fn save_debug_log(args: SaveDebugLogArgs, ctx: Ctx_<'_>) -> Res<String> {
    let app = &ctx.app;
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(CommandError::io)?;
    let stamp = crate::logs::iso_now().replace([':', '.'], "-");
    let file = dir.join(format!("dbd-map-overlay-debug-{stamp}.log"));
    let mut ui_log = args.ui_log;
    if ui_log.len() > MAX_UI_LOG {
        let cut = (0..=MAX_UI_LOG)
            .rev()
            .find(|i| ui_log.is_char_boundary(*i))
            .unwrap_or(0);
        ui_log.truncate(cut);
    }
    let content = format!(
        "DBD Map Overlay {version} ({os}/{arch})\nSettings: {settings}\nLobby: {lobby}\nPlayer: {player}\n\n--- backend ---\n{backend}\n--- interface ---\n{ui_log}\n",
        version = app.package_info().version,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        settings = ctx.settings.reportable(),
        lobby = {
            // The join code would let anyone with the log into the lobby.
            let mut lobby = ctx.lobby.snapshot();
            lobby.code = lobby.code.map(|_| "<hidden>".to_owned());
            serde_json::to_string(&lobby).unwrap_or_default()
        },
        player = serde_json::to_string(&ctx.player.snapshot()).unwrap_or_default(),
        backend = ctx.logs.dump(),
    );
    dbd_services::fs::write_atomic(&file, content.as_bytes())
        .await
        .map_err(CommandError::io)?;
    if let Err(e) = app.opener().reveal_item_in_dir(&file) {
        tracing::debug!(error = %e, "debug log: cannot reveal");
    }
    Ok(file.display().to_string())
}

// ---------------------------------------------------------------- settings

#[tauri::command]
pub async fn get_settings(ctx: Ctx_<'_>) -> Res<Settings> {
    Ok(ctx.settings.get())
}

#[tauri::command]
pub async fn set_setting(args: SettingChange, ctx: Ctx_<'_>) -> Res<Settings> {
    ctx.apply_setting(args)
}

// ---------------------------------------------------------------- library

#[tauri::command]
pub async fn get_library(ctx: Ctx_<'_>) -> Res<Library> {
    Ok(ctx.library.snapshot())
}

#[tauri::command]
pub async fn sync_maps(ctx: Ctx_<'_>) -> Res<SyncSummary> {
    Ok(Arc::clone(&ctx).sync_maps(false).await)
}

/// Raw body: the image; header [`CUSTOM_NAME_HEADER`]: the percent-encoded name.
#[tauri::command]
pub async fn add_custom_map(request: Request<'_>, ctx: Ctx_<'_>) -> Res<MapEntry> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(CommandError::invalid("body"));
    };
    let name = request
        .headers()
        .get(CUSTOM_NAME_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(dbd_core::assets::decode_component)
        .ok_or_else(|| CommandError::invalid("name"))?;
    ctx.library.add_custom(&name, bytes.clone()).await
}

#[tauri::command]
pub async fn delete_custom_map(args: DeleteCustomMapArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.delete_custom(&args.path).await
}

// ---------------------------------------------------------------- player

#[tauri::command]
pub async fn player_state(ctx: Ctx_<'_>) -> Res<PlayerState> {
    Ok(ctx.player.snapshot())
}

#[tauri::command]
pub async fn show_map(args: ShowMapArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.show_path(&args.path)
}

#[tauri::command]
pub async fn toggle_map(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.set_toggle(args.on);
    Ok(())
}

#[tauri::command]
pub async fn set_preview(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    let settings = ctx.settings.get();
    ctx.player.set_preview(ctx.stage(&settings), args.on);
    Ok(())
}

#[tauri::command]
pub async fn set_positioning(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    let settings = ctx.settings.get();
    ctx.player.set_positioning(ctx.stage(&settings), args.on);
    Ok(())
}

#[tauri::command]
pub async fn set_gallery_creator(args: GalleryCreatorArgs, ctx: Ctx_<'_>) -> Res<()> {
    let creator = args.creator.trim();
    if !creator.is_empty() {
        ctx.retarget_creator(creator);
    }
    Ok(())
}

#[tauri::command]
pub async fn open_obs(ctx: Ctx_<'_>) -> Res<()> {
    ctx.overlay.open_obs().map_err(CommandError::internal)?;
    ctx.render();
    Ok(())
}

// ---------------------------------------------------------------- detection

#[tauri::command]
pub async fn detection_state(ctx: Ctx_<'_>) -> Res<DetectionState> {
    Ok(ctx.detection.snapshot())
}

#[tauri::command]
pub async fn set_detection_enabled(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.set_detection_enabled(args.on)
}

// ---------------------------------------------------------------- lobby

#[tauri::command]
pub async fn lobby_state(ctx: Ctx_<'_>) -> Res<LobbyView> {
    Ok(ctx.lobby.snapshot())
}

#[tauri::command]
pub async fn lobby_create(ctx: Ctx_<'_>) -> Res<()> {
    ctx.lobby.create().await
}

#[tauri::command]
pub async fn lobby_join(args: LobbyJoinArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.lobby.join(&args.code).await
}

#[tauri::command]
pub async fn lobby_set_open(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.lobby.set_open(args.on).await
}

#[tauri::command]
pub async fn lobby_leave(ctx: Ctx_<'_>) -> Res<()> {
    ctx.lobby.leave().await
}

#[tauri::command]
pub async fn lobby_refresh(ctx: Ctx_<'_>) -> Res<()> {
    if !ctx.lobby.is_joined() {
        return Err(CommandError::NotInLobby);
    }
    ctx.lobby.poke();
    Ok(())
}

// ---------------------------------------------------------------- hotkeys

#[tauri::command]
pub async fn hotkeys_state(ctx: Ctx_<'_>) -> Res<HotkeysView> {
    Ok(ctx.hotkeys.snapshot())
}

#[tauri::command]
pub async fn save_map_hotkey(args: SaveMapHotkeyArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.hotkeys
        .save_map(&ctx.settings.get(), &args.accelerator, &args.map_key)?;
    ctx.reload_hotkeys();
    Ok(())
}

#[tauri::command]
pub async fn delete_map_hotkey(args: DeleteMapHotkeyArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.hotkeys.delete_map(&args.id)?;
    ctx.reload_hotkeys();
    Ok(())
}

#[tauri::command]
pub async fn save_system_hotkey(args: SaveSystemHotkeyArgs, ctx: Ctx_<'_>) -> Res<()> {
    let accelerator = dbd_core::hotkeys::canonical_accelerator(&args.accelerator);
    ctx.hotkeys
        .check_system(&ctx.settings.get(), args.action, &accelerator)?;
    ctx.settings.update(|s| s.set_accelerator(args.action, accelerator));
    ctx.reload_hotkeys();
    Ok(())
}

#[tauri::command]
pub async fn reset_system_hotkey(args: ResetSystemHotkeyArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.settings
        .update(|s| s.set_accelerator(args.action, args.action.default_accelerator().to_owned()));
    ctx.reload_hotkeys();
    Ok(())
}

#[tauri::command]
pub async fn suspend_hotkeys(args: ToggleArgs, ctx: Ctx_<'_>) -> Res<()> {
    ctx.hotkeys.set_suspended(args.on);
    ctx.reload_hotkeys();
    Ok(())
}

// ---------------------------------------------------------------- docs, Stream Deck, updates

#[tauri::command]
pub async fn get_doc(args: GetDocArgs, ctx: Ctx_<'_>) -> Res<String> {
    let name = match args.page {
        DocPage::Faq => DocName::Faq,
        DocPage::Changelog => DocName::Changelog,
        DocPage::Credits => DocName::Credits,
        DocPage::Privacy => DocName::Privacy,
    };
    ctx.docs
        .get(name)
        .await
        .map_err(|e| CommandError::Network { detail: e.to_string() })
}

#[tauri::command]
pub async fn pick_directory(ctx: Ctx_<'_>) -> Res<Option<String>> {
    let picked = ctx.app.dialog().file().blocking_pick_folder();
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let shown = path.display().to_string();
    ctx.picked_dirs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(path);
    Ok(Some(shown))
}

#[tauri::command]
pub async fn create_streamdeck(args: StreamDeckArgs, ctx: Ctx_<'_>) -> Res<StreamDeckResult> {
    let mut realms: IndexMap<String, Vec<String>> = IndexMap::new();
    for entry in ctx
        .library
        .snapshot()
        .entries
        .iter()
        .filter(|e| e.source == MapSource::Photo && e.creator == args.creator)
    {
        realms.entry(entry.realm.clone()).or_default().push(entry.map.clone());
    }
    let request = StreamDeckRequest {
        install_type: match args.install {
            StreamDeckInstall::Flatpak => InstallType::Flatpak,
            StreamDeckInstall::System => InstallType::System,
        },
        output_dir: args.output_dir.map(PathBuf::from),
        button_count: args.button_count,
        command_prefix: Some(
            args.command_prefix
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| STREAMDECK_COMMAND.to_owned()),
        ),
        creator: args.creator,
        realms,
    };
    let allowed: Vec<PathBuf> = ctx
        .picked_dirs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .cloned()
        .collect();
    let home = ctx.app.path().home_dir().map_err(CommandError::io)?;
    let result = dbd_services::streamdeck::create(&request, &allowed, &home)
        .await
        .map_err(|e| CommandError::invalid(e.to_string()))?;
    Ok(StreamDeckResult {
        pages: u32::try_from(result.pages).unwrap_or(u32::MAX),
        dir: result.dir.display().to_string(),
    })
}

#[tauri::command]
pub async fn update_state(ctx: Ctx_<'_>) -> Res<UpdateStatus> {
    Ok(ctx.update.borrow().clone())
}

#[tauri::command]
pub async fn install_update(ctx: Ctx_<'_>) -> Res<()> {
    crate::updater::install(&ctx)
}
