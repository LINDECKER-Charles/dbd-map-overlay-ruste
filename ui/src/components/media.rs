use dbd_core::MapEntry;
use leptos::prelude::*;

use crate::icons::{I, icon20};
use crate::ipc::{full_url, thumb_url};
use crate::state::store;

/// Map image: the thumbnail, then the full image if the thumbnail fails, then
/// a placeholder. Decorative: the map name is always written next to it.
#[component]
pub fn MapThumb(entry: MapEntry) -> impl IntoView {
    let stage = RwSignal::new(0u8);
    let version = Memo::new(move |_| store().library.with(|l| l.as_ref().map_or(0, |l| l.custom_version)));
    let src = move || match stage.get() {
        0 => Some(thumb_url(&entry, version.get())),
        1 => Some(full_url(&entry, version.get())),
        _ => None,
    };
    view! {
        {move || match src() {
            Some(url) => {
                view! {
                    <img
                        src=url
                        alt=""
                        loading="lazy"
                        decoding="async"
                        draggable="false"
                        on:error=move |_| stage.update(|s| *s += 1)
                    />
                }
                    .into_any()
            }
            None => view! { <span class="carte-map__repli">{icon20(I::Image)}</span> }.into_any(),
        }}
    }
}
