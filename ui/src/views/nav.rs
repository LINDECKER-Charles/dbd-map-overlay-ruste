use dbd_core::ipc::{DocPage, UpdateStatus, cmd};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::IgnoredAny;

use crate::actions::{CONTRIBUTE_URL, open_external, toast};
use crate::i18n::{Strings, t, t_untracked};
use crate::icons::{I, icon, icon20};
use crate::ipc::invoke;
use crate::route::{Route, SettingsTab};
use crate::state::{ToastKind, store};

fn nav_link(route: Route, glyph: I, label: fn(&Strings) -> &'static str, small: bool) -> impl IntoView {
    let store = store();
    let current = move || (store.route.get().section() == route.section()).then_some("page");
    view! {
        <li>
            <a
                class="nav__lien"
                class:nav__lien--petit=small
                href=route.href()
                aria-current=current
                title=move || label(t())
            >
                {if small { icon(glyph).into_any() } else { icon20(glyph).into_any() }}
                <span class="nav__libelle">{move || label(t())}</span>
            </a>
        </li>
    }
}

fn update_block() -> impl IntoView {
    let update = store().update;
    let install = move |_| {
        spawn_local(async {
            if invoke::<IgnoredAny>(cmd::INSTALL_UPDATE).await.is_err() {
                toast(ToastKind::Error, t_untracked().update_failed);
            }
        });
    };
    move || {
        let t = t();
        match update.get() {
            UpdateStatus::Downloading { version, percent } => Some(
                view! {
                    <div class="maj" role="status">
                        <p class="maj__titre">
                            {icon(I::Download)}
                            <span class="maj__texte">{(t.update_downloading)(&version, percent)}</span>
                        </p>
                    </div>
                }
                .into_any(),
            ),
            UpdateStatus::Ready { version } => Some(
                view! {
                    <div class="maj" role="status">
                        <p class="maj__titre">
                            {icon(I::News)}
                            <span class="maj__texte">{(t.update_ready)(&version)}</span>
                        </p>
                        <p class="t-doux maj__texte">{t.update_ready_text}</p>
                        <button type="button" class="btn btn--secondaire btn--compact" title=t.update_install on:click=install>
                            {icon(I::Refresh)}
                            <span class="maj__texte">{t.update_install}</span>
                        </button>
                    </div>
                }
                .into_any(),
            ),
            UpdateStatus::Failed { detail } => Some(
                view! {
                    <div class="maj" title=detail>
                        <p class="maj__titre">
                            {icon(I::Warning)}
                            <span class="maj__texte">{t.update_failed}</span>
                        </p>
                    </div>
                }
                .into_any(),
            ),
            UpdateStatus::Idle | UpdateStatus::Checking | UpdateStatus::UpToDate => None,
        }
    }
}

#[component]
pub fn Nav() -> impl IntoView {
    let store = store();
    let version = move || store.info.with(|i| i.as_ref().map(|i| (t().version)(&i.version)));
    view! {
        <nav class="nav" aria-label=move || t().nav_label>
            <a class="nav__marque" href=Route::Maps.href()>
                <img class="nav__logo" src="assets/logo.webp" alt="" width="36" height="36" />
                <span class="nav__nom">"DBD Map Overlay"</span>
            </a>
            <div class="nav__defile">
                <ul class="nav__groupe" role="list">
                    {nav_link(Route::Maps, I::Maps, |t| t.nav_maps, false)}
                    {nav_link(Route::Lobby, I::Lobby, |t| t.nav_lobby, false)}
                    {nav_link(Route::Custom, I::Custom, |t| t.nav_custom, false)}
                    {nav_link(Route::Settings(SettingsTab::General), I::Settings, |t| t.nav_settings, false)}
                </ul>
                <ul class="nav__groupe" role="list" aria-label=move || t().nav_help_label>
                    {nav_link(Route::Doc(DocPage::Faq), I::Help, |t| t.nav_faq, true)}
                    {nav_link(Route::Doc(DocPage::Changelog), I::News, |t| t.nav_changelog, true)}
                    {nav_link(Route::Doc(DocPage::Credits), I::Info, |t| t.nav_credits, true)}
                    {nav_link(Route::Doc(DocPage::Privacy), I::Shield, |t| t.nav_privacy, true)}
                    <li>
                        <button
                            type="button"
                            class="nav__lien nav__lien--petit nav__lien--bouton"
                            title=move || t().nav_contribute
                            on:click=move |_| open_external(CONTRIBUTE_URL.to_owned())
                        >
                            {icon(I::External)}
                            <span class="nav__libelle">{move || t().nav_contribute}</span>
                            <span class="sr-only">{move || format!(" ({})", t().opens_in_browser)}</span>
                        </button>
                    </li>
                </ul>
                <div class="nav__pied">
                    {update_block()}
                    <p class="nav__mention">{move || t().legal_notice}</p>
                    // Narrow window: the notice collapses to a link to Credits, where it is in full.
                    <a
                        class="nav__mention-lien"
                        href=Route::Doc(DocPage::Credits).href()
                        title=move || t().legal_notice
                        aria-label=move || t().legal_notice
                    >
                        {icon20(I::Info)}
                    </a>
                    <p class="nav__version">{version}</p>
                </div>
            </div>
        </nav>
    }
}
