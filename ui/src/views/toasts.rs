use leptos::prelude::*;

use crate::actions::{dismiss, run_toast_action};
use crate::i18n::t;
use crate::icons::{I, icon};
use crate::state::{ToastKind, store};

/// Bottom-right stack. Successes and information are announced politely,
/// warnings and errors assertively.
#[component]
pub fn Toasts() -> impl IntoView {
    let toasts = store().toasts;
    let list = move |urgent: bool| {
        view! {
            <For
                each=move || {
                    toasts
                        .get()
                        .into_iter()
                        .filter(move |t| matches!(t.kind, ToastKind::Warning | ToastKind::Error) == urgent)
                        .collect::<Vec<_>>()
                }
                key=|toast| toast.id
                children=move |toast| {
                    let (class, glyph) = match toast.kind {
                        ToastKind::Info => ("avis avis--info", I::Info),
                        ToastKind::Success => ("avis avis--succes", I::Check),
                        ToastKind::Warning => ("avis avis--alerte", I::Warning),
                        ToastKind::Error => ("avis avis--erreur", I::Warning),
                    };
                    let id = toast.id;
                    view! {
                        <div class=class>
                            {icon(glyph)}
                            <div class="avis__corps">
                                <p>{toast.text.clone()}</p>
                                {toast
                                    .action
                                    .clone()
                                    .map(|(label, action)| {
                                        view! {
                                            <button
                                                type="button"
                                                class="btn btn--secondaire"
                                                on:click=move |_| {
                                                    run_toast_action(&action);
                                                    dismiss(id);
                                                }
                                            >
                                                {label}
                                            </button>
                                        }
                                    })}
                            </div>
                            <button
                                type="button"
                                class="btn btn--icone btn--discret"
                                aria-label=move || t().close
                                on:click=move |_| dismiss(id)
                            >
                                {icon(I::Close)}
                            </button>
                        </div>
                    }
                }
            />
        }
    };
    view! {
        <div class="avis-pile">
            <div role="status" aria-live="polite" style="display: contents">
                {list(false)}
            </div>
            <div role="alert" aria-live="assertive" style="display: contents">
                {list(true)}
            </div>
        </div>
    }
}
