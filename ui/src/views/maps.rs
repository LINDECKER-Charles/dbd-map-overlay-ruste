use std::time::Duration;

use dbd_core::ipc::{GalleryCreatorArgs, Showing, SyncSummary, cmd};
use dbd_core::{MapEntry, fold_name};
use indexmap::IndexMap;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;
use wasm_bindgen::JsCast;

use super::page::PageHeader;
use crate::actions::{show_map, sync_maps};
use crate::components::{MapThumb, Note, NoteKind};
use crate::format::{ago, now_ms, realm_banner};
use crate::i18n::t;
use crate::icons::{I, icon, icon20};
use crate::ipc::invoke_with;
use crate::route::hash_param;
use crate::state::store;

const SEARCH_DEBOUNCE_MS: u64 = 120;
const BATCH_CARDS: usize = 48;

/// Which body the gallery shows; switching it is the only full rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyState {
    Loading,
    Empty,
    NoMatch,
    Grouped,
    Ranked,
}

/// Raises `shown` by a batch per animation frame until `len` cards are shown.
/// A newer gallery bumps `generation`, which stops this run.
fn reveal(shown: RwSignal<usize>, len: usize, generation: StoredValue<u64>, run: u64) {
    if shown.get_untracked() >= len {
        return;
    }
    request_animation_frame(move || {
        if generation.get_value() != run {
            return;
        }
        shown.update(|s| *s += BATCH_CARDS);
        reveal(shown, len, generation, run);
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RealmGroup {
    /// Folded realm name: spelling variants of a realm share a section.
    key: String,
    name: String,
    entries: Vec<MapEntry>,
}

impl RealmGroup {
    /// Changes whenever the group's content does, so a keyed list re-renders it.
    fn signature(&self) -> String {
        format!(
            "{}|{}|{}",
            self.key,
            self.entries.len(),
            self.entries.last().map_or("", |e| e.path.as_str())
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Gallery {
    Grouped(Vec<RealmGroup>),
    /// Search results keep the search ranking.
    Ranked(Vec<MapEntry>),
}

impl Gallery {
    fn len(&self) -> usize {
        match self {
            Self::Grouped(groups) => groups.iter().map(|g| g.entries.len()).sum(),
            Self::Ranked(entries) => entries.len(),
        }
    }
}

fn group_by_realm<'a>(entries: impl IntoIterator<Item = &'a MapEntry>) -> Vec<RealmGroup> {
    let mut groups: IndexMap<String, RealmGroup> = IndexMap::new();
    for entry in entries {
        let key = fold_name(&entry.realm);
        groups
            .entry(key.clone())
            .or_insert_with(|| RealmGroup {
                key,
                name: entry.realm.clone(),
                entries: Vec::new(),
            })
            .entries
            .push(entry.clone());
    }
    groups.into_values().collect()
}

fn is_typing_target(ev: &web_sys::KeyboardEvent) -> bool {
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
}

#[component]
pub fn Maps() -> impl IntoView {
    let store = store();
    let initial = hash_param("q").unwrap_or_default();
    let query = RwSignal::new(initial.clone());
    let applied = RwSignal::new(initial);
    let pending = StoredValue::new(None::<TimeoutHandle>);
    let search_ref = NodeRef::<html::Input>::new();

    let set_query = move |value: String| {
        query.set(value);
        if let Some(handle) = pending.get_value() {
            handle.clear();
        }
        let handle = set_timeout_with_handle(
            move || applied.set(query.get_untracked()),
            Duration::from_millis(SEARCH_DEBOUNCE_MS),
        )
        .ok();
        pending.set_value(handle);
    };
    let clear_query = move || {
        query.set(String::new());
        applied.set(String::new());
    };

    // `/` focuses the search, as in most galleries.
    let shortcut = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "/"
            && !ev.ctrl_key()
            && !ev.alt_key()
            && !ev.meta_key()
            && !is_typing_target(&ev)
            && let Some(input) = search_ref.get_untracked()
        {
            ev.prevent_default();
            let _ = input.focus();
        }
    });
    on_cleanup(move || shortcut.remove());

    let creator = store.gallery_creator;
    let set_creator = move |value: String| {
        creator.set(value.clone());
        spawn_local(async move {
            let _ =
                invoke_with::<_, IgnoredAny>(cmd::SET_GALLERY_CREATOR, &GalleryCreatorArgs { creator: value }).await;
        });
    };

    let gallery = Memo::new(move |_| {
        let catalog = store.catalog.get();
        let q = applied.get();
        let creator = creator.get();
        if q.trim().is_empty() {
            Gallery::Grouped(group_by_realm(
                catalog
                    .entries()
                    .iter()
                    .filter(|e| creator.is_empty() || e.creator == creator),
            ))
        } else {
            Gallery::Ranked(catalog.search(&q, &creator).into_iter().cloned().collect())
        }
    });
    let creators = Memo::new(move |_| {
        store
            .catalog
            .with(|c| c.creators().into_iter().map(str::to_owned).collect::<Vec<_>>())
    });
    let current_path = Memo::new(move |_| {
        store.player.with(|p| match &p.showing {
            Some(Showing::Map { entry, .. }) => Some(entry.path.clone()),
            _ => None,
        })
    });
    let loaded = Memo::new(move |_| store.library.with(Option::is_some));
    let total = Memo::new(move |_| store.catalog.with(|c| c.entries().len()));

    let toolbar = view! {
        <div class="outils">
            <div class="champ">
                <label class="champ__libelle" for="recherche-maps">
                    {move || t().search_label}
                </label>
                <div class="saisie-boite saisie-boite--icone">
                    <span class="saisie-boite__icone">{icon(I::Search)}</span>
                    <input
                        id="recherche-maps"
                        node_ref=search_ref
                        class="saisie"
                        type="search"
                        autocomplete="off"
                        spellcheck="false"
                        aria-keyshortcuts="/"
                        placeholder=move || t().search_placeholder
                        prop:value=move || query.get()
                        on:input=move |ev| set_query(event_target_value(&ev))
                        on:keydown=move |ev| {
                            if ev.key() == "Escape" && !query.get_untracked().is_empty() {
                                ev.prevent_default();
                                clear_query();
                            }
                        }
                    />
                    <span class="saisie-boite__actions">
                        <Show when=move || !query.get().is_empty()>
                            <button
                                type="button"
                                class="btn btn--icone"
                                aria-label=move || t().search_clear
                                on:click=move |_| {
                                    clear_query();
                                    if let Some(input) = search_ref.get_untracked() {
                                        let _ = input.focus();
                                    }
                                }
                            >
                                {icon(I::Close)}
                            </button>
                        </Show>
                    </span>
                </div>
            </div>
            <div class="champ">
                <label class="champ__libelle" for="createur-maps">
                    {move || t().creator_label}
                </label>
                <select
                    id="createur-maps"
                    class="liste"
                    aria-describedby="createur-maps-aide"
                    prop:value=move || creator.get()
                    on:change=move |ev| set_creator(event_target_value(&ev))
                >
                    <option value="" selected=move || creator.with(String::is_empty)>
                        {move || t().creator_all}
                    </option>
                    <For each=move || creators.get() key=Clone::clone let:name>
                        <option value=name.clone() lang="en" selected={
                            let name = name.clone();
                            move || creator.with(|c| *c == name)
                        }>
                            {name.clone()}
                        </option>
                    </For>
                </select>
            </div>
            <div class="outils__ligne">
                <p aria-live="polite">
                    {move || {
                        let n = gallery.with(Gallery::len);
                        let q = applied.get();
                        if q.trim().is_empty() { (t().maps_count)(n) } else { (t().maps_count_query)(n, q.trim()) }
                    }}
                </p>
                <p class="sr-only" id="createur-maps-aide">{move || t().creator_help}</p>
                {sync_status()}
            </div>
        </div>
    };

    // Cards are built in batches, one per animation frame, so the first rows
    // paint at once whatever the library size; sections off screen also skip
    // layout and paint (`content-visibility`).
    let shown = RwSignal::new(BATCH_CARDS);
    let generation = StoredValue::new(0u64);
    Effect::new(move |_| {
        let len = gallery.with(Gallery::len);
        let current = generation.get_value() + 1;
        generation.set_value(current);
        shown.set(BATCH_CARDS);
        reveal(shown, len, generation, current);
    });

    let state = Memo::new(move |_| {
        if !loaded.get() {
            BodyState::Loading
        } else if total.get() == 0 {
            BodyState::Empty
        } else {
            gallery.with(|g| match g {
                _ if g.len() == 0 => BodyState::NoMatch,
                Gallery::Grouped(_) => BodyState::Grouped,
                Gallery::Ranked(_) => BodyState::Ranked,
            })
        }
    });
    let groups = move || match gallery.get() {
        Gallery::Grouped(groups) => {
            let limit = shown.get();
            let mut cards = 0;
            groups
                .into_iter()
                .take_while(|g| {
                    let fits = cards < limit;
                    cards += g.entries.len();
                    fits
                })
                .collect()
        }
        Gallery::Ranked(_) => Vec::new(),
    };
    let ranked = move || match gallery.get() {
        Gallery::Ranked(entries) => entries.into_iter().take(shown.get()).collect(),
        Gallery::Grouped(_) => Vec::new(),
    };

    let body = move || match state.get() {
        BodyState::Loading => skeleton().into_any(),
        BodyState::Empty => view! {
            <div class="vide">
                <span class="vide__icone">{icon20(I::Download)}</span>
                <h2 class="vide__titre">{move || t().maps_empty_title}</h2>
                <p class="vide__texte">{move || t().maps_empty_text}</p>
                <button type="button" class="btn btn--principal" on:click=move |_| sync_maps()>
                    {icon(I::Refresh)} {move || t().sync_now}
                </button>
            </div>
        }
        .into_any(),
        BodyState::NoMatch => view! {
            <div class="vide">
                <span class="vide__icone">{icon20(I::Search)}</span>
                <h2 class="vide__titre">
                    {move || {
                        let q = applied.get();
                        if q.trim().is_empty() {
                            t().maps_no_creator_match.to_owned()
                        } else {
                            (t().maps_no_match_title)(q.trim())
                        }
                    }}
                </h2>
                <p class="vide__texte">{move || t().maps_no_match_text}</p>
                <button
                    type="button"
                    class="btn btn--secondaire"
                    on:click=move |_| {
                        clear_query();
                        set_creator(String::new());
                    }
                >
                    {move || t().clear_filters}
                </button>
            </div>
        }
        .into_any(),
        BodyState::Grouped => view! {
            <For each=groups key=RealmGroup::signature let:group>
                <RealmSection group=group current=current_path />
            </For>
        }
        .into_any(),
        BodyState::Ranked => view! {
            <section class="realm" aria-labelledby="resultats-titre">
                <h2 class="sr-only" id="resultats-titre">{move || t().results_title}</h2>
                <ul class="grille" role="list">
                    <For each=ranked key=|e| e.path.clone() let:entry>
                        <li><MapCard entry=entry current=current_path show_realm=true /></li>
                    </For>
                </ul>
            </section>
        }
        .into_any(),
    };

    view! {
        <div class="page">
            <PageHeader title=move || t().maps_title intent=move || t().maps_intent />
            {toolbar}
            {load_error()}
            <div>{body}</div>
        </div>
    }
}

fn skeleton() -> impl IntoView {
    view! {
        <ul class="grille" role="list" aria-hidden="true">
            {(0..8).map(|_| view! { <li class="squelette carte-squelette"></li> }).collect_view()}
        </ul>
    }
}

fn load_error() -> impl IntoView {
    let store = store();
    move || {
        store.library.with(|l| l.as_ref().and_then(|l| l.load_error.clone())).map(|detail| {
            view! {
                <Note kind=NoteKind::Error title=move || t().maps_load_error_title>
                    <p>{move || t().maps_load_error_text}</p>
                    <details>
                        <summary>{move || t().details}</summary>
                        <code>{detail}</code>
                    </details>
                    <div>
                        <button type="button" class="btn btn--secondaire btn--compact" on:click=move |_| sync_maps()>
                            {icon(I::Refresh)} {move || t().sync_now}
                        </button>
                    </div>
                </Note>
            }
        })
    }
}

/// Last sync outcome, with a retry.
fn sync_status() -> impl IntoView {
    let store = store();
    let tick = RwSignal::new(now_ms());
    let interval = set_interval_with_handle(move || tick.set(now_ms()), Duration::from_secs(15)).ok();
    on_cleanup(move || {
        if let Some(handle) = interval {
            handle.clear();
        }
    });
    let summary = move || {
        let t = t();
        let lang = store.lang.get();
        let now = tick.get();
        store
            .library
            .with(|l| l.as_ref().and_then(|l| l.last_sync.clone()))
            .map(|sync| match sync {
                SyncSummary::Ok { failed, at, .. } => {
                    let mut text = (t.sync_ok)(&ago(at, now, lang, t));
                    if failed > 0 {
                        text = format!("{text} ({})", (t.sync_partial)(failed));
                    }
                    (false, text)
                }
                SyncSummary::Failed { offline, .. } => (
                    true,
                    if offline { t.sync_failed_offline } else { t.sync_failed }.to_owned(),
                ),
            })
    };
    view! {
        <p class="synchro" class:synchro--echec=move || summary().is_some_and(|(failed, _)| failed)>
            {move || {
                summary()
                    .map(|(failed, text)| {
                        view! {
                            {if failed { icon(I::Warning).into_any() } else { icon(I::Check).into_any() }}
                            <span>{text}</span>
                        }
                    })
            }}
            <button
                type="button"
                class="btn btn--discret btn--compact"
                disabled=move || store.syncing.get()
                on:click=move |_| sync_maps()
            >
                {move || if store.syncing.get() { t().syncing } else { t().sync_now }}
            </button>
        </p>
    }
}

#[component]
fn RealmSection(group: RealmGroup, current: Memo<Option<String>>) -> impl IntoView {
    let heading_id = format!("realm-{}", group.key.replace(' ', "-"));
    let banner = realm_banner(&group.name);
    let count = group.entries.len();
    let entries = group.entries;
    view! {
        <section class="realm" aria-labelledby=heading_id.clone()>
            <header class="realm__banniere">
                {banner
                    .map(|slug| {
                        view! {
                            <img
                                class="realm__image"
                                src=format!("assets/realms/{slug}.webp")
                                alt=""
                                loading="lazy"
                                decoding="async"
                                on:error=|ev| {
                                    if let Some(img) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
                                        img.set_hidden(true);
                                    }
                                }
                            />
                        }
                    })}
                <h2 class="realm__nom" id=heading_id.clone() lang="en">{group.name}</h2>
                <span class="realm__compte">{move || (t().realm_count)(count)}</span>
            </header>
            <ul class="grille" role="list">
                {entries
                    .into_iter()
                    .map(|entry| view! { <li><MapCard entry=entry current=current show_realm=false /></li> })
                    .collect_view()}
            </ul>
        </section>
    }
}

#[component]
fn MapCard(entry: MapEntry, current: Memo<Option<String>>, show_realm: bool) -> impl IntoView {
    let path = entry.path.clone();
    let on_overlay = {
        let path = path.clone();
        Memo::new(move |_| current.with(|c| c.as_deref() == Some(path.as_str())))
    };
    let meta = if show_realm {
        format!("{} · {}", entry.realm, entry.creator)
    } else {
        entry.creator.clone()
    };
    view! {
        <button
            type="button"
            class="carte-map"
            aria-pressed=move || on_overlay.get().to_string()
            on:click=move |_| show_map(path.clone())
        >
            <Show when=move || on_overlay.get()>
                <span class="carte-map__puce">
                    <span class="etiquette etiquette--rouge">{icon(I::Eye)} {move || t().on_overlay}</span>
                </span>
            </Show>
            <span class="carte-map__media">
                <MapThumb entry=entry.clone() />
            </span>
            <span class="carte-map__corps">
                <span class="carte-map__nom" lang="en" title=entry.base.clone()>{entry.base.clone()}</span>
                <span class="carte-map__meta" lang="en">{meta}</span>
            </span>
        </button>
    }
}
