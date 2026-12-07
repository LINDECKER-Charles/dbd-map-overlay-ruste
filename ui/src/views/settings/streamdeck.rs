use dbd_core::ipc::{CommandError, Platform, StreamDeckArgs, StreamDeckInstall, StreamDeckResult, cmd};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::actions::{CLI_DOCS_URL, STREAM_CONTROLLER_URL, open_external, toast};
use crate::components::{Note, NoteKind, Segments};
use crate::i18n::{t, t_untracked};
use crate::icons::{I, icon};
use crate::ipc::{invoke, invoke_with};
use crate::state::{ToastKind, store};

const BUTTONS_MIN: u32 = 4;
const BUTTONS_MAX: u32 = 64;
const BUTTONS_DEFAULT: u32 = 15;

fn external_link(url: &'static str, label: fn() -> &'static str) -> impl IntoView {
    view! {
        <button type="button" class="lien" on:click=move |_| open_external(url.to_owned())>
            {move || label()}
            <span class="sr-only">{move || format!(" ({})", t().opens_in_browser)}</span>
        </button>
    }
}

#[component]
pub fn StreamDeck() -> impl IntoView {
    let store = store();
    let linux = Memo::new(move |_| {
        store
            .info
            .with(|i| i.as_ref().is_some_and(|i| i.platform == Platform::Linux))
    });
    let install = RwSignal::new(StreamDeckInstall::Flatpak);
    let buttons = RwSignal::new(BUTTONS_DEFAULT.to_string());
    let creator = RwSignal::new(
        store
            .settings
            .with_untracked(|s| s.as_ref().map(|s| s.preferred_creator.clone()).unwrap_or_default()),
    );
    let prefix = RwSignal::new(String::new());
    let folder = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let creators = Memo::new(move |_| {
        store.catalog.with(|c| {
            c.creators()
                .into_iter()
                .filter(|c| *c != dbd_core::path::CUSTOM_BUCKET)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    });
    let button_count = Memo::new(move |_| {
        buttons
            .with(|b| b.trim().parse::<u32>().ok())
            .filter(|n| (BUTTONS_MIN..=BUTTONS_MAX).contains(n))
    });

    let browse = move |_| {
        spawn_local(async move {
            if let Ok(Some(dir)) = invoke::<Option<String>>(cmd::PICK_DIRECTORY).await {
                folder.set(Some(dir));
                error.set(None);
            }
        });
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let t = t_untracked();
        let Some(button_count) = button_count.get_untracked() else {
            error.set(Some(t.sd_buttons_help.to_owned()));
            return;
        };
        let creator = creator.get_untracked();
        if creator.is_empty() {
            error.set(Some(t.sd_need_creator.to_owned()));
            return;
        }
        let install = install.get_untracked();
        let output_dir = folder.get_untracked();
        if install == StreamDeckInstall::System && output_dir.is_none() {
            error.set(Some(t.sd_need_folder.to_owned()));
            return;
        }
        let prefix = prefix.get_untracked();
        let args = StreamDeckArgs {
            install,
            output_dir: if install == StreamDeckInstall::System {
                output_dir
            } else {
                None
            },
            button_count,
            command_prefix: (!prefix.trim().is_empty()).then(|| prefix.trim().to_owned()),
            creator,
        };
        error.set(None);
        busy.set(true);
        spawn_local(async move {
            let result = invoke_with::<_, StreamDeckResult>(cmd::CREATE_STREAMDECK, &args).await;
            busy.set(false);
            let t = t_untracked();
            match result {
                Ok(done) => toast(ToastKind::Success, (t.sd_created)(done.pages, &done.dir)),
                Err(CommandError::InvalidInput { detail }) => error.set(Some(format!("{} ({detail})", t.sd_failed))),
                Err(_) => error.set(Some(t.sd_failed.to_owned())),
            }
        });
    };

    view! {
        <div class="reglages">
            <Note kind=NoteKind::Info>
                <p>{move || t().sd_note}</p>
                <p class="btn-rangee">
                    {external_link(STREAM_CONTROLLER_URL, || t().sd_link_app)}
                    {external_link(CLI_DOCS_URL, || t().sd_link_cli)}
                </p>
            </Note>
            <Show when=move || !linux.get()>
                <Note kind=NoteKind::Warning>
                    <p>{move || t().sd_not_linux}</p>
                </Note>
            </Show>
            <form class="reglages__groupe" on:submit=submit novalidate aria-labelledby="sd-titre">
                <h2 class="reglages__titre" id="sd-titre">{move || t().tab_streamdeck}</h2>
                <div class="champ">
                    <span class="champ__libelle" id="sd-install">{move || t().sd_install_label}</span>
                    <Segments
                        label=move || t().sd_install_label
                        labelled_by="sd-install".to_owned()
                        options=vec![
                            (StreamDeckInstall::Flatpak, (move || t().sd_flatpak).into()),
                            (StreamDeckInstall::System, (move || t().sd_system).into()),
                        ]
                        value=install
                        on_change=Callback::new(move |v| install.set(v))
                    />
                    <p class="champ__aide">
                        {move || if install.get() == StreamDeckInstall::Flatpak { t().sd_flatpak_help } else { t().sd_system_help }}
                    </p>
                </div>
                <Show when=move || install.get() == StreamDeckInstall::System>
                    <div class="champ">
                        <span class="champ__libelle" id="sd-dossier">{move || t().sd_folder_label}</span>
                        <div class="ligne-action">
                            <p class="t-doux" aria-labelledby="sd-dossier" style="overflow-wrap: anywhere">
                                {move || folder.get().unwrap_or_else(|| t().sd_folder_none.to_owned())}
                            </p>
                            <button type="button" class="btn btn--neutre btn--compact" on:click=browse>
                                {icon(I::Folder)}
                                {move || t().sd_browse}
                            </button>
                        </div>
                    </div>
                </Show>
                <div class="reglages__deux">
                    <label class="champ">
                        <span class="champ__libelle">{move || t().sd_creator_label}</span>
                        <select
                            class="liste"
                            prop:value=move || creator.get()
                            on:change=move |ev| creator.set(event_target_value(&ev))
                        >
                            <option value="" disabled selected=move || creator.with(String::is_empty)>
                                {move || t().sd_select_creator}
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
                    </label>
                    <label class="champ">
                        <span class="champ__libelle">{move || t().sd_buttons_label}</span>
                        <input
                            class="saisie"
                            type="number"
                            inputmode="numeric"
                            min=BUTTONS_MIN
                            max=BUTTONS_MAX
                            aria-invalid=move || button_count.get().is_none().to_string()
                            aria-describedby="sd-boutons-aide"
                            prop:value=move || buttons.get()
                            on:input=move |ev| buttons.set(event_target_value(&ev))
                        />
                        <span class="champ__aide" id="sd-boutons-aide">{move || t().sd_buttons_help}</span>
                    </label>
                </div>
                <label class="champ">
                    <span class="champ__libelle">{move || t().sd_prefix_label}</span>
                    <input
                        class="saisie"
                        type="text"
                        spellcheck="false"
                        autocomplete="off"
                        placeholder="dbd-map-overlay"
                        aria-describedby="sd-prefixe-aide"
                        prop:value=move || prefix.get()
                        on:input=move |ev| prefix.set(event_target_value(&ev))
                    />
                    <span class="champ__aide" id="sd-prefixe-aide">{move || t().sd_prefix_help}</span>
                </label>
                <p class="champ__aide">{icon(I::Info)} " " {move || t().sd_icons_note}</p>
                <p class="champ__erreur" role="alert">
                    {move || error.get().map(|e| view! { {icon(I::Warning)} <span>{e}</span> })}
                </p>
                <div class="btn-rangee">
                    <button
                        type="submit"
                        class="btn btn--principal"
                        disabled=move || busy.get()
                        aria-busy=move || busy.get().to_string()
                    >
                        {move || busy.get().then(|| view! { <span class="spinner" aria-hidden="true"></span> })}
                        {move || t().sd_create}
                    </button>
                </div>
            </form>
        </div>
    }
}
