//! Notification-area icon: open the window, show/hide the map, quit.
//! Menu callbacks run on the main thread: they only spawn work.

use std::sync::Arc;

use dbd_core::Settings;
use dbd_core::settings::UiLanguage;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::ctx::Ctx;

const TRAY_ID: &str = "main";
const OPEN: &str = "open";
const TOGGLE: &str = "toggle";
const QUIT: &str = "quit";

struct Labels {
    open: &'static str,
    toggle: &'static str,
    quit: &'static str,
}

fn labels(language: UiLanguage) -> Labels {
    match language {
        UiLanguage::Fr => Labels {
            open: "Ouvrir DBD Map Overlay",
            toggle: "Afficher / masquer la carte",
            quit: "Quitter",
        },
        UiLanguage::En => Labels {
            open: "Open DBD Map Overlay",
            toggle: "Show / hide the map",
            quit: "Quit",
        },
    }
}

fn menu(app: &AppHandle, language: UiLanguage) -> tauri::Result<Menu<Wry>> {
    let l = labels(language);
    Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, OPEN, l.open, true, None::<&str>)?,
            &MenuItem::with_id(app, TOGGLE, l.toggle, true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, QUIT, l.quit, true, None::<&str>)?,
        ],
    )
}

pub fn create(app: &AppHandle, settings: &Settings) -> tauri::Result<TrayIcon> {
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("DBD Map Overlay")
        .menu(&menu(app, settings.ui_language)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| on_menu(app, &event))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)
}

/// Relabels the menu after an interface language change.
pub fn refresh(app: &AppHandle, settings: &Settings) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    match menu(app, settings.ui_language) {
        Ok(menu) => {
            if let Err(e) = tray.set_menu(Some(menu)) {
                tracing::warn!(error = %e, "tray: cannot relabel");
            }
        }
        Err(e) => tracing::warn!(error = %e, "tray: cannot build the menu"),
    }
}

fn on_menu(app: &AppHandle, event: &MenuEvent) {
    match event.id().as_ref() {
        OPEN => crate::show_main(app),
        TOGGLE => {
            let ctx = Arc::clone(&app.state::<Arc<Ctx>>());
            tauri::async_runtime::spawn(async move { ctx.toggle() });
        }
        QUIT => app.exit(0),
        _ => {}
    }
}
