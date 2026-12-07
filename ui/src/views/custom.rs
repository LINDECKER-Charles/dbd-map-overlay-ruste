use dbd_core::ipc::{CUSTOM_NAME_HEADER, CommandError, DeleteCustomMapArgs, MAX_CUSTOM_IMAGE_BYTES, cmd};
use dbd_core::{MapEntry, MapSource};
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use super::page::PageHeader;
use crate::actions::{show_map, toast};
use crate::components::{Dialog, MapThumb, Note, NoteKind};
use crate::format::{file_stem, safe_map_name};
use crate::i18n::{t, t_untracked};
use crate::icons::{I, icon, icon20};
use crate::ipc::{invoke_raw, invoke_with};
use crate::state::{ToastKind, store};

const ACCEPTED_TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// The image waiting to be added: the file itself and its preview URL.
struct Picked {
    file: web_sys::File,
    preview: String,
}

impl Drop for Picked {
    fn drop(&mut self) {
        let _ = web_sys::Url::revoke_object_url(&self.preview);
    }
}

fn custom_entries() -> Memo<Vec<MapEntry>> {
    let store = store();
    Memo::new(move |_| {
        store.library.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.entries
                        .iter()
                        .filter(|e| e.source == MapSource::Custom)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        })
    })
}

fn encode_header(value: &str) -> String {
    js_sys::encode_uri_component(value).as_string().unwrap_or_default()
}

async fn read_bytes(file: &web_sys::File) -> Option<Vec<u8>> {
    let buffer = JsFuture::from(file.array_buffer()).await.ok()?;
    Some(js_sys::Uint8Array::new(&buffer).to_vec())
}

#[component]
pub fn CustomMaps() -> impl IntoView {
    let entries = custom_entries();
    let pending_delete = RwSignal::new(None::<MapEntry>);
    #[cfg(debug_assertions)]
    if crate::route::hash_param("open").as_deref() == Some("delete") {
        Effect::new(move |opened: Option<bool>| {
            let first = entries.with(|e| e.first().cloned());
            if opened != Some(true) && first.is_some() {
                pending_delete.set(first);
                return true;
            }
            opened.unwrap_or(false)
        });
    }
    view! {
        <div class="page">
            <PageHeader title=move || t().custom_title intent=move || t().custom_intent />
            <div class="perso">
                <ImportPanel entries=entries />
                <section class="panneau" aria-labelledby="perso-liste">
                    <h2 class="panneau__titre" id="perso-liste">{move || t().custom_list_title}</h2>
                    {move || {
                        if store().library.with(Option::is_none) {
                            return view! { <div class="squelette carte-squelette" aria-hidden="true"></div> }.into_any();
                        }
                        if entries.with(Vec::is_empty) {
                            return view! {
                                <div class="vide vide--compact">
                                    <span class="vide__icone">{icon20(I::Image)}</span>
                                    <p class="vide__titre">{move || t().custom_empty_title}</p>
                                    <p class="vide__texte">{move || t().custom_empty_text}</p>
                                </div>
                            }
                            .into_any();
                        }
                        view! {
                            <ul class="grille grille--perso" role="list">
                                <For each=move || entries.get() key=|e| e.path.clone() let:entry>
                                    <li><CustomCard entry=entry on_delete=Callback::new(move |e| pending_delete.set(Some(e))) /></li>
                                </For>
                            </ul>
                        }
                        .into_any()
                    }}
                </section>
            </div>
            <DeleteDialog pending=pending_delete />
        </div>
    }
}

#[component]
fn CustomCard(entry: MapEntry, on_delete: Callback<MapEntry>) -> impl IntoView {
    let name = entry.base.clone();
    let path = entry.path.clone();
    let show_label = (t_untracked().custom_show_label)(&name);
    let delete_label = (t_untracked().custom_delete_label)(&name);
    let target = entry.clone();
    view! {
        <article class="carte-perso">
            <div class="carte-map__media">
                <MapThumb entry=entry.clone() />
            </div>
            <div class="carte-perso__pied">
                <p class="carte-map__nom" lang="en" title=name.clone()>{name.clone()}</p>
                <div class="carte-perso__actions">
                    <button
                        type="button"
                        class="btn btn--secondaire btn--compact"
                        aria-label=show_label
                        on:click=move |_| show_map(path.clone())
                    >
                        {icon(I::Eye)}
                        <span aria-hidden="true">{move || t().custom_show}</span>
                    </button>
                    <button
                        type="button"
                        class="btn btn--icone btn--discret"
                        aria-label=delete_label
                        title=move || t().delete_confirm
                        on:click=move |_| on_delete.run(target.clone())
                    >
                        {icon(I::Trash)}
                    </button>
                </div>
            </div>
        </article>
    }
}

#[component]
fn ImportPanel(entries: Memo<Vec<MapEntry>>) -> impl IntoView {
    let picked = RwSignal::new_local(None::<Picked>);
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<&'static str>);
    let hovering = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let input = NodeRef::<html::Input>::new();

    let accept = move |file: web_sys::File| {
        let t = t_untracked();
        if !ACCEPTED_TYPES.contains(&file.type_().as_str()) {
            error.set(Some(t.custom_not_image));
            return;
        }
        if file.size() > MAX_CUSTOM_IMAGE_BYTES as f64 {
            error.set(Some(t.custom_too_large));
            return;
        }
        let Ok(preview) = web_sys::Url::create_object_url_with_blob(&file) else {
            error.set(Some(t.custom_not_image));
            return;
        };
        error.set(None);
        if name.with_untracked(String::is_empty) || picked.with_untracked(Option::is_some) {
            name.set(safe_map_name(file_stem(&file.name())));
        }
        picked.set(Some(Picked { file, preview }));
    };

    let on_pick = move |ev: leptos::ev::Event| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else {
            return;
        };
        if let Some(file) = target.files().and_then(|f| f.get(0)) {
            accept(file);
        }
        // Picking the same file again must still fire `change`.
        target.set_value("");
    };
    let on_drop = move |ev: leptos::ev::DragEvent| {
        ev.prevent_default();
        hovering.set(false);
        if let Some(file) = ev.data_transfer().and_then(|d| d.files()).and_then(|f| f.get(0)) {
            accept(file);
        }
    };
    let on_drag_over = move |ev: leptos::ev::DragEvent| {
        ev.prevent_default();
        if let Some(dt) = ev.data_transfer() {
            dt.set_drop_effect("copy");
        }
        hovering.set(true);
    };

    let replaces = Memo::new(move |_| {
        let wanted = safe_map_name(&name.get());
        entries.with(|list| list.iter().any(|e| !wanted.is_empty() && e.base == wanted))
    });

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let t = t_untracked();
        let Some(file) = picked.with_untracked(|p| p.as_ref().map(|p| p.file.clone())) else {
            error.set(Some(t.custom_not_image));
            return;
        };
        let wanted = safe_map_name(&name.get_untracked());
        if wanted.is_empty() {
            error.set(Some(t.custom_name_missing));
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let t = t_untracked();
            let result = match read_bytes(&file).await {
                Some(bytes) => {
                    invoke_raw::<IgnoredAny>(
                        cmd::ADD_CUSTOM_MAP,
                        &bytes,
                        &[(CUSTOM_NAME_HEADER, encode_header(&wanted))],
                    )
                    .await
                }
                None => Err(CommandError::NotAnImage),
            };
            busy.set(false);
            match result {
                Ok(_) => {
                    toast(ToastKind::Success, (t.custom_added)(&wanted));
                    picked.set(None);
                    name.set(String::new());
                }
                Err(CommandError::NotAnImage) => error.set(Some(t.custom_not_image)),
                Err(CommandError::TooLarge) => error.set(Some(t.custom_too_large)),
                Err(CommandError::InvalidInput { .. }) => error.set(Some(t.custom_name_missing)),
                Err(_) => error.set(Some(t.custom_failed)),
            }
        });
    };

    view! {
        <form class="panneau" aria-labelledby="perso-import" on:submit=submit novalidate>
            <h2 class="panneau__titre" id="perso-import">{move || t().import_title}</h2>
            <label
                class="depot"
                class:depot--rempli=move || picked.with(Option::is_some)
                data-survol=move || hovering.get().to_string()
                on:dragover=on_drag_over
                on:dragenter=move |ev: leptos::ev::DragEvent| {
                    ev.prevent_default();
                    hovering.set(true);
                }
                on:dragleave=move |_| hovering.set(false)
                on:drop=on_drop
            >
                <input
                    node_ref=input
                    class="sr-only"
                    type="file"
                    accept=ACCEPTED_TYPES.join(",")
                    aria-describedby="perso-formats"
                    on:change=on_pick
                />
                {move || match picked.with(|p| p.as_ref().map(|p| p.preview.clone())) {
                    Some(url) => view! {
                        <img class="depot__apercu" src=url alt="" />
                        <span class="t-petit t-doux">{move || t().drop_change}</span>
                    }
                    .into_any(),
                    None => view! {
                        <span class="vide__icone" aria-hidden="true">{icon20(I::Upload)}</span>
                        <span class="depot__titre">{move || t().drop_title}</span>
                        <span class="t-doux">{move || t().drop_choose}</span>
                    }
                    .into_any(),
                }}
                <span class="t-petit t-doux" id="perso-formats">
                    {move || t().drop_formats}
                    {move || {
                        picked
                            .with(|p| p.as_ref().map(|p| format!(" {}", p.file.name())))
                    }}
                </span>
            </label>
            <div class="champ">
                <label class="champ__libelle" for="perso-nom">{move || t().custom_name_label}</label>
                <input
                    id="perso-nom"
                    class="saisie"
                    type="text"
                    lang="en"
                    maxlength="120"
                    autocomplete="off"
                    aria-describedby="perso-nom-aide"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
                <p class="champ__aide" id="perso-nom-aide">
                    {move || {
                        if replaces.get() {
                            (t().custom_name_replace)(&safe_map_name(&name.get()))
                        } else {
                            t().custom_name_help.to_owned()
                        }
                    }}
                </p>
            </div>
            <p class="champ__erreur" role="alert">
                {move || error.get().map(|e| view! { {icon(I::Warning)} <span>{e}</span> })}
            </p>
            <div class="btn-rangee">
                <button
                    type="submit"
                    class="btn btn--principal"
                    disabled=move || busy.get() || picked.with(Option::is_none)
                    aria-busy=move || busy.get().to_string()
                >
                    {move || busy.get().then(|| view! { <span class="spinner" aria-hidden="true"></span> })}
                    {icon(I::Plus)}
                    {move || t().custom_add}
                </button>
            </div>
            <p class="t-petit t-doux">{move || t().custom_terms}</p>
        </form>
    }
}

#[component]
fn DeleteDialog(pending: RwSignal<Option<MapEntry>>) -> impl IntoView {
    let open = Signal::derive(move || pending.with(Option::is_some));
    let busy = RwSignal::new(false);
    let failed = RwSignal::new(false);
    let close = Callback::new(move |()| {
        pending.set(None);
        failed.set(false);
    });
    let confirm = move |_| {
        let Some(entry) = pending.get_untracked() else { return };
        busy.set(true);
        spawn_local(async move {
            let result = invoke_with::<_, IgnoredAny>(
                cmd::DELETE_CUSTOM_MAP,
                &DeleteCustomMapArgs {
                    path: entry.path.clone(),
                },
            )
            .await;
            busy.set(false);
            if result.is_ok() {
                toast(ToastKind::Success, (t_untracked().deleted)(&entry.base));
                pending.set(None);
            } else {
                failed.set(true);
            }
        });
    };
    let title = move || pending.with(|p| p.as_ref().map(|e| (t().delete_title)(&e.base)).unwrap_or_default());
    view! {
        <Dialog open=open title=title on_close=close>
            <p class="dialogue__texte">{move || t().delete_text}</p>
            <Show when=move || failed.get()>
                <Note kind=NoteKind::Error alert=true>
                    <p>{move || t().delete_failed}</p>
                </Note>
            </Show>
            <div class="dialogue__pied">
                <button type="button" class="btn btn--neutre" autofocus on:click=move |_| close.run(())>
                    {move || t().cancel}
                </button>
                <button
                    type="button"
                    class="btn btn--principal"
                    disabled=move || busy.get()
                    aria-busy=move || busy.get().to_string()
                    on:click=confirm
                >
                    {icon(I::Trash)}
                    {move || t().delete_confirm}
                </button>
            </div>
        </Dialog>
    }
}
