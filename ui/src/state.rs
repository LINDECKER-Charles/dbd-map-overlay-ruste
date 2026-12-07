//! Window-wide state: one signal per backend snapshot, kept current by the
//! matching event, plus the few pieces of UI state shared between views.

use std::cell::OnceCell;
use std::sync::Arc;

use dbd_core::Catalog;
use dbd_core::MapSource;
use dbd_core::ipc::{
    AppInfo, CommandError, DetectionState, DisplayInfo, HotkeysView, Library, LobbyView, Notice, PlayerState,
    StartupState, UpdateStatus, cmd, event,
};
use dbd_core::settings::{Settings, UiLanguage};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;

use crate::i18n::html_lang;
use crate::ipc::{self, invoke, listen};
use crate::logbook;
use crate::route::Route;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// What a toast button does. Data, not a closure, so toasts stay plain values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastAction {
    Go(Route),
    Sync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
    pub action: Option<(String, ToastAction)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Store {
    pub info: RwSignal<Option<AppInfo>>,
    pub settings: RwSignal<Option<Settings>>,
    pub lang: Memo<UiLanguage>,
    pub startup: RwSignal<StartupState>,
    pub boot_error: RwSignal<Option<CommandError>>,
    pub library: RwSignal<Option<Library>>,
    pub catalog: RwSignal<Arc<Catalog>>,
    pub player: RwSignal<PlayerState>,
    pub detection: RwSignal<Option<DetectionState>>,
    pub lobby: RwSignal<Option<LobbyView>>,
    pub hotkeys: RwSignal<HotkeysView>,
    pub update: RwSignal<UpdateStatus>,
    pub displays: RwSignal<Vec<DisplayInfo>>,
    pub route: RwSignal<Route>,
    pub gallery_creator: RwSignal<String>,
    pub page_visible: RwSignal<bool>,
    pub language_dialog: RwSignal<bool>,
    pub syncing: RwSignal<bool>,
    pub toasts: RwSignal<Vec<Toast>>,
    pub next_toast: StoredValue<u64>,
}

thread_local! {
    static STORE: OnceCell<Store> = const { OnceCell::new() };
}

/// The window's store. Created by [`init`] before the first view renders.
pub fn store() -> Store {
    STORE.with(|s| *s.get().expect("store initialised before use"))
}

fn current_hash() -> String {
    window().location().hash().unwrap_or_default()
}

pub fn init() -> Store {
    let settings = RwSignal::new(None::<Settings>);
    let store = Store {
        info: RwSignal::new(None),
        settings,
        lang: Memo::new(move |_| settings.with(|s| s.as_ref().map(|s| s.ui_language).unwrap_or_default())),
        startup: RwSignal::new(StartupState::Starting),
        boot_error: RwSignal::new(None),
        library: RwSignal::new(None),
        catalog: RwSignal::new(Arc::new(Catalog::default())),
        player: RwSignal::new(PlayerState::default()),
        detection: RwSignal::new(None),
        lobby: RwSignal::new(None),
        hotkeys: RwSignal::new(HotkeysView::default()),
        update: RwSignal::new(UpdateStatus::Idle),
        displays: RwSignal::new(Vec::new()),
        route: RwSignal::new(Route::parse(&current_hash())),
        gallery_creator: RwSignal::new(String::new()),
        page_visible: RwSignal::new(true),
        language_dialog: RwSignal::new(false),
        syncing: RwSignal::new(false),
        toasts: RwSignal::new(Vec::new()),
        next_toast: StoredValue::new(0),
    };
    STORE.with(|s| {
        let _ = s.set(store);
    });

    // The catalogue (search, grouping, hotkey lookups) follows the library.
    Effect::new(move |_| {
        let catalog = store.library.with(|library| {
            library.as_ref().map(|library| {
                let paths = |source| {
                    library
                        .entries
                        .iter()
                        .filter(move |e| e.source == source)
                        .map(|e| e.path.clone())
                        .collect::<Vec<_>>()
                };
                Catalog::new(paths(MapSource::Custom), paths(MapSource::Photo))
            })
        });
        store.catalog.set(Arc::new(catalog.unwrap_or_default()));
    });

    Effect::new(move |_| {
        let lang = html_lang(store.lang.get());
        if let Some(root) = document().document_element() {
            let _ = root.set_attribute("lang", lang);
        }
    });

    // Window-lifetime listeners: their handles are never removed.
    let _ = window_event_listener(leptos::ev::hashchange, move |_| {
        store.route.set(Route::parse(&current_hash()));
    });
    // `visibilitychange` fires on the document and bubbles to the window.
    let _ = window_event_listener(leptos::ev::visibilitychange, move |_| {
        store
            .page_visible
            .set(document().visibility_state() == web_sys::VisibilityState::Visible);
    });

    spawn_local(bootstrap(store));
    store
}

async fn subscribe<T: DeserializeOwned + 'static>(name: &'static str, apply: impl Fn(T) + 'static) {
    if let Err(e) = listen(name, apply).await {
        logbook::log(format!("state::listen::{name} {e}"));
    }
}

async fn fetch<T: DeserializeOwned>(command: &str, apply: impl FnOnce(T)) -> Result<(), CommandError> {
    let value = invoke::<T>(command).await?;
    apply(value);
    Ok(())
}

/// Subscribes first, then reads every snapshot: an update sent in between is
/// either in the snapshot or delivered by the event.
async fn bootstrap(store: Store) {
    subscribe(event::SETTINGS, move |s: Settings| store.settings.set(Some(s))).await;
    subscribe(event::STARTUP, move |s: StartupState| store.startup.set(s)).await;
    subscribe(event::LIBRARY, move |l: Library| {
        store.library.set(Some(l));
        store.syncing.set(false);
    })
    .await;
    subscribe(event::PLAYER, move |p: PlayerState| store.player.set(p)).await;
    subscribe(event::DETECTION, move |d: DetectionState| store.detection.set(Some(d))).await;
    subscribe(event::LOBBY, move |l: LobbyView| store.lobby.set(Some(l))).await;
    subscribe(event::HOTKEYS, move |h: HotkeysView| store.hotkeys.set(h)).await;
    subscribe(event::UPDATE, move |u: UpdateStatus| store.update.set(u)).await;
    subscribe(event::NOTICE, move |n: Notice| crate::actions::notice(&n)).await;

    let essential = async {
        fetch(cmd::APP_INFO, |info: AppInfo| {
            ipc::set_image_origin(&info.image_origin);
            store.info.set(Some(info));
        })
        .await?;
        fetch(cmd::GET_SETTINGS, |s: Settings| {
            store.gallery_creator.set(s.preferred_creator.clone());
            store.settings.set(Some(s));
        })
        .await?;
        fetch(cmd::STARTUP_STATE, |s: StartupState| store.startup.set(s)).await
    };
    if let Err(e) = essential.await {
        store.boot_error.set(Some(e));
        return;
    }

    let optional = [
        fetch(cmd::GET_LIBRARY, move |l: Library| store.library.set(Some(l))).await,
        fetch(cmd::PLAYER_STATE, move |p: PlayerState| store.player.set(p)).await,
        fetch(cmd::DETECTION_STATE, move |d: DetectionState| {
            store.detection.set(Some(d));
        })
        .await,
        fetch(cmd::LOBBY_STATE, move |l: LobbyView| store.lobby.set(Some(l))).await,
        fetch(cmd::HOTKEYS_STATE, move |h: HotkeysView| store.hotkeys.set(h)).await,
        fetch(cmd::UPDATE_STATE, move |u: UpdateStatus| store.update.set(u)).await,
        fetch(cmd::GET_DISPLAYS, move |d: Vec<DisplayInfo>| store.displays.set(d)).await,
    ];
    for result in optional {
        if let Err(e) = result {
            logbook::log(format!("state::bootstrap {e}"));
        }
    }
    if store.library.with_untracked(Option::is_none) {
        // Keep the gallery usable: an unreadable library shows as empty.
        store.library.set(Some(Library::default()));
    }
}
