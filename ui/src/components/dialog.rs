use leptos::html;
use leptos::prelude::*;
use leptos::text_prop::TextProp;

use super::next_id;
use crate::i18n::t;
use crate::icons::{I, icon};

/// The single modal shell of the app, on the native `<dialog>`: focus trap,
/// Escape and focus return come from the platform. Content is mounted only
/// while open, so every opening starts from a clean state. Clicking the
/// backdrop does not close it (a typed value would be lost).
#[component]
pub fn Dialog(
    #[prop(into)] open: Signal<bool>,
    #[prop(into)] title: TextProp,
    on_close: Callback<()>,
    #[prop(optional)] wide: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let node = NodeRef::<html::Dialog>::new();
    let title_id = next_id("dialogue");
    Effect::new(move |_| {
        let wanted = open.get();
        let Some(dialog) = node.get() else { return };
        if wanted && !dialog.open() {
            let _ = dialog.show_modal();
        } else if !wanted && dialog.open() {
            dialog.close();
        }
    });
    let heading_id = title_id.clone();
    view! {
        <dialog
            node_ref=node
            class="dialogue"
            class:dialogue--large=wide
            aria-labelledby=title_id
            on:close=move |_| {
                if open.get_untracked() {
                    on_close.run(());
                }
            }
        >
            <Show when=move || open.get()>
                <div class="dialogue__forme">
                    <div class="dialogue__tete">
                        <h2 class="dialogue__titre" id=heading_id.clone()>
                            {
                                let title = title.clone();
                                move || title.get().into_owned()
                            }
                        </h2>
                        <button
                            type="button"
                            class="btn btn--compact btn--icone btn--discret"
                            aria-label=move || t().close
                            on:click=move |_| on_close.run(())
                        >
                            {icon(I::Close)}
                        </button>
                    </div>
                    {children()}
                </div>
            </Show>
        </dialog>
    }
}
