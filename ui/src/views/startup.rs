use std::time::Duration;

use dbd_core::ipc::StartupState;
use leptos::prelude::*;

use crate::actions::toast_with;
use crate::components::{Note, NoteKind};
use crate::i18n::{t, t_untracked};
use crate::icons::{I, icon};
use crate::route::Route;
use crate::state::{ToastAction, ToastKind, store};

fn phase_text(state: &StartupState) -> String {
    let t = t();
    match state {
        StartupState::Starting => t.startup_starting.to_owned(),
        StartupState::CheckingCatalog => t.startup_checking.to_owned(),
        StartupState::Downloading { name, done, total } => {
            let short = name.rsplit(['/', '\\']).next().unwrap_or(name);
            (t.startup_downloading)(short, *done, *total)
        }
        StartupState::LoadingMaps => t.startup_loading.to_owned(),
        StartupState::Thumbnails { done, total } => (t.startup_thumbnails)(*done, *total),
        StartupState::Ready => t.startup_ready.to_owned(),
    }
}

fn progress(state: &StartupState) -> Option<f64> {
    match state {
        StartupState::Downloading { done, total, .. } | StartupState::Thumbnails { done, total } if *total > 0 => {
            Some(f64::from(*done) / f64::from(*total))
        }
        _ => None,
    }
}

/// Startup veil: shown until the backend is ready and the library is loaded.
#[component]
pub fn Startup() -> impl IntoView {
    let store = store();
    let ready =
        Memo::new(move |_| store.startup.with(|s| *s == StartupState::Ready) && store.library.with(Option::is_some));
    let leaving = RwSignal::new(false);
    let gone = RwSignal::new(false);
    let tipped = StoredValue::new(false);

    Effect::new(move |_| {
        if !ready.get() || tipped.get_value() {
            return;
        }
        tipped.set_value(true);
        leaving.set(true);
        set_timeout(move || gone.set(true), Duration::from_millis(350));
        let show_tip = store
            .settings
            .with_untracked(|s| s.as_ref().is_some_and(|s| s.onboarded && !s.disable_faq_popup));
        if show_tip {
            let t = t_untracked();
            toast_with(
                ToastKind::Info,
                t.faq_tip,
                t.faq_open,
                ToastAction::Go(Route::Doc(dbd_core::ipc::DocPage::Faq)),
            );
        }
    });

    let bar = move || {
        let state = store.startup.get();
        match progress(&state) {
            Some(ratio) => view! {
                <div
                    class="progression"
                    role="progressbar"
                    aria-valuemin="0"
                    aria-valuemax="100"
                    aria-valuenow=format!("{:.0}", ratio * 100.0)
                    aria-valuetext=phase_text(&state)
                >
                    <div class="progression__barre" style=format!("width: {:.1}%", ratio * 100.0)></div>
                </div>
            }
            .into_any(),
            None => view! {
                <div class="progression progression--indeterminee" role="progressbar" aria-valuetext=phase_text(&state)>
                    <div class="progression__barre"></div>
                </div>
            }
            .into_any(),
        }
    };

    view! {
        <Show when=move || !gone.get()>
            <div
                class="demarrage"
                data-sortie=move || leaving.get().to_string()
                role="dialog"
                aria-modal="true"
                aria-label="DBD Map Overlay"
                aria-busy=move || (!ready.get()).to_string()
            >
                <div class="demarrage__boite">
                    <img class="demarrage__logo" src="assets/logo.webp" alt="" width="96" height="96" />
                    <p class="demarrage__nom">"DBD Map Overlay"</p>
                    {move || match store.boot_error.get() {
                        Some(error) => view! {
                            <div class="demarrage__erreur">
                                <Note kind=NoteKind::Error title=move || t().startup_failed_title alert=true>
                                    <p>{move || t().startup_failed_text}</p>
                                    <details>
                                        <summary>{move || t().details}</summary>
                                        <code>{error.to_string()}</code>
                                    </details>
                                    <div>
                                        <button
                                            type="button"
                                            class="btn btn--secondaire btn--compact"
                                            on:click=|_| {
                                                let _ = window().location().reload();
                                            }
                                        >
                                            {icon(I::Refresh)}
                                            {move || t().retry}
                                        </button>
                                    </div>
                                </Note>
                            </div>
                        }
                        .into_any(),
                        None => view! {
                            {bar}
                            <p class="demarrage__phase" aria-live="polite">
                                {move || phase_text(&store.startup.get())}
                            </p>
                        }
                        .into_any(),
                    }}
                </div>
            </div>
        </Show>
    }
}
