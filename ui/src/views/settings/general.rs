use dbd_core::ipc::{SaveDebugLogArgs, cmd};
use dbd_core::settings::{SettingChange, UiLanguage};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::setting;
use crate::actions::{set_setting, toast};
use crate::components::{Segments, Switch};
use crate::i18n::{t, t_untracked};
use crate::icons::{I, icon};
use crate::ipc::invoke_with;
use crate::logbook;
use crate::state::ToastKind;

#[component]
pub fn General() -> impl IntoView {
    let ui_language = setting(|s| s.ui_language);
    let tray = setting(|s| s.minimize_to_tray);
    let faq_tip = setting(|s| !s.disable_faq_popup);
    let saving = RwSignal::new(false);

    let save_log = move |_| {
        saving.set(true);
        logbook::log("debug log requested from settings");
        spawn_local(async move {
            let args = SaveDebugLogArgs {
                ui_log: logbook::dump(),
            };
            let result = invoke_with::<_, String>(cmd::SAVE_DEBUG_LOG, &args).await;
            saving.set(false);
            let t = t_untracked();
            match result {
                Ok(path) => toast(ToastKind::Success, (t.debug_log_saved)(&path)),
                Err(_) => toast(ToastKind::Error, t.debug_log_failed),
            }
        });
    };

    view! {
        <div class="reglages">
            <section class="reglages__groupe" aria-labelledby="general-app">
                <h2 class="reglages__titre" id="general-app">{move || t().general_app_title}</h2>
                <div class="champ">
                    <span class="champ__libelle" id="langue-ui">{move || t().ui_language_label}</span>
                    <Segments
                        label=move || t().ui_language_label
                        labelled_by="langue-ui".to_owned()
                        options=vec![(UiLanguage::Fr, "Français".into()), (UiLanguage::En, "English".into())]
                        value=ui_language
                        on_change=Callback::new(|lang| set_setting(SettingChange::UiLanguage(lang)))
                    />
                </div>
                <Switch
                    label=move || t().tray_label
                    help=move || t().tray_help
                    checked=tray
                    on_change=Callback::new(|on| set_setting(SettingChange::MinimizeToTray(on)))
                />
                <Switch
                    label=move || t().faq_tip_label
                    help=move || t().faq_tip_help
                    checked=faq_tip
                    on_change=Callback::new(|on: bool| set_setting(SettingChange::DisableFaqPopup(!on)))
                />
            </section>
            <section class="reglages__groupe" aria-labelledby="general-assistance">
                <h2 class="reglages__titre" id="general-assistance">{move || t().general_support_title}</h2>
                <div class="ligne-action">
                    <div>
                        <p class="t-etiquette">{move || t().debug_log_label}</p>
                        <p class="champ__aide">{move || t().debug_log_help}</p>
                    </div>
                    <button
                        type="button"
                        class="btn btn--neutre"
                        disabled=move || saving.get()
                        aria-busy=move || saving.get().to_string()
                        on:click=save_log
                    >
                        {icon(I::Download)}
                        {move || t().debug_log_save}
                    </button>
                </div>
            </section>
        </div>
    }
}
