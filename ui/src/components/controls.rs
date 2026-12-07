use std::time::Duration;

use leptos::prelude::*;
use leptos::text_prop::TextProp;
use wasm_bindgen::JsCast;

use super::next_id;
use crate::icons::{I, icon};

fn text(prop: &TextProp) -> impl Fn() -> String + Send + Sync + 'static + use<> {
    let prop = prop.clone();
    move || prop.get().into_owned()
}

// ---------------------------------------------------------------- switch

/// Yes/no with an immediate effect (`role="switch"`). The whole row is the
/// control; the help line is part of its accessible description.
#[component]
pub fn Switch(
    #[prop(into)] label: TextProp,
    #[prop(optional, into)] help: Option<TextProp>,
    #[prop(into)] checked: Signal<bool>,
    on_change: Callback<bool>,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional)] compact: bool,
) -> impl IntoView {
    let help_id = next_id("aide");
    let described = help.as_ref().map(|_| help_id.clone());
    view! {
        <button
            type="button"
            role="switch"
            class="interrupteur"
            class:interrupteur--compact=compact
            aria-checked=move || checked.get().to_string()
            aria-describedby=described
            disabled=move || disabled.get()
            on:click=move |_| on_change.run(!checked.get_untracked())
        >
            <span class="interrupteur__texte">
                <span class="interrupteur__libelle">{text(&label)}</span>
                {help.map(|help| view! { <span class="interrupteur__aide" id=help_id>{text(&help)}</span> })}
            </span>
            <span class="interrupteur__piste" aria-hidden="true"></span>
        </button>
    }
}

// ---------------------------------------------------------------- segments

/// Moves focus to the `index`-th option of the group holding the event target.
fn focus_option(ev: &web_sys::KeyboardEvent, index: usize) {
    let option = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.parent_element())
        .and_then(|group| group.children().item(index as u32))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(option) = option {
        let _ = option.focus();
    }
}

/// One of 2 to 4 short choices: a radio group drawn as joined buttons, with
/// arrow keys moving the selection (APG radio group).
#[component]
pub fn Segments<T>(
    #[prop(into)] label: TextProp,
    options: Vec<(T, TextProp)>,
    #[prop(into)] value: Signal<T>,
    on_change: Callback<T>,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional, into)] labelled_by: Option<String>,
) -> impl IntoView
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    let count = options.len();
    let values: Vec<T> = options.iter().map(|(v, _)| v.clone()).collect();
    let values = StoredValue::new(values);
    let aria_label = labelled_by.is_none().then(|| text(&label));
    let buttons = options
        .into_iter()
        .enumerate()
        .map(|(index, (option, caption))| {
            let selected = {
                let option = option.clone();
                Signal::derive(move || value.with(|v| *v == option))
            };
            let pick = option.clone();
            view! {
                <button
                    type="button"
                    role="radio"
                    class="segments__opt"
                    aria-checked=move || selected.get().to_string()
                    tabindex=move || if selected.get() { "0" } else { "-1" }
                    disabled=move || disabled.get()
                    on:click=move |_| on_change.run(pick.clone())
                    on:keydown=move |ev| {
                        let step: isize = match ev.key().as_str() {
                            "ArrowRight" | "ArrowDown" => 1,
                            "ArrowLeft" | "ArrowUp" => -1,
                            _ => return,
                        };
                        ev.prevent_default();
                        let next = (index as isize + step).rem_euclid(count as isize) as usize;
                        focus_option(&ev, next);
                        if let Some(v) = values.with_value(|vs| vs.get(next).cloned()) {
                            on_change.run(v);
                        }
                    }
                >
                    {text(&caption)}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="segments" role="radiogroup" aria-label=aria_label aria-labelledby=labelled_by>
            {buttons}
        </div>
    }
}

// ---------------------------------------------------------------- slider

/// A bounded number on a continuous scale. While the thumb moves, changes are
/// sent at most every 60 ms and the incoming snapshots are ignored for this
/// value; the final value is sent on release.
#[component]
pub fn Slider(
    #[prop(into)] label: TextProp,
    min: f64,
    max: f64,
    step: f64,
    #[prop(into)] value: Signal<f64>,
    format: fn(f64) -> String,
    on_change: Callback<f64>,
    #[prop(optional, into)] disabled: Signal<bool>,
) -> impl IntoView {
    let id = next_id("curseur");
    let local = RwSignal::new(None::<f64>);
    let armed = StoredValue::new(false);
    let last_sent = StoredValue::new(f64::NAN);
    let shown = Signal::derive(move || local.get().unwrap_or_else(|| value.get()));

    let send = move |v: f64| {
        if (last_sent.get_value() - v).abs() > f64::EPSILON || last_sent.get_value().is_nan() {
            last_sent.set_value(v);
            on_change.run(v);
        }
    };
    let flush = move || {
        armed.set_value(false);
        if let Some(v) = local.get_untracked() {
            send(v);
        }
    };
    let on_input = move |ev: leptos::ev::Event| {
        let Ok(v) = event_target_value(&ev).parse::<f64>() else {
            return;
        };
        local.set(Some(v));
        if !armed.get_value() {
            armed.set_value(true);
            send(v);
            set_timeout(flush, Duration::from_millis(60));
        }
    };
    let on_commit = move |ev: leptos::ev::Event| {
        if let Ok(v) = event_target_value(&ev).parse::<f64>() {
            send(v);
        }
        local.set(None);
        last_sent.set_value(f64::NAN);
    };
    let percent = move || {
        let span = (max - min).max(f64::EPSILON);
        format!("--pct: {:.2}%", (shown.get() - min) / span * 100.0)
    };
    view! {
        <div class="champ">
            <div class="champ__libelle-ligne">
                <label class="champ__libelle" for=id.clone()>{text(&label)}</label>
                <span class="champ__valeur" aria-hidden="true">{move || format(shown.get())}</span>
            </div>
            <input
                id=id
                class="curseur"
                type="range"
                min=min
                max=max
                step=step
                prop:value=move || shown.get().to_string()
                style=percent
                aria-valuetext=move || format(shown.get())
                disabled=move || disabled.get()
                on:input=on_input
                on:change=on_commit
            />
        </div>
    }
}

// ---------------------------------------------------------------- notes

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Info,
    Warning,
    Error,
}

/// Inline message. `alert` announces it (an error that just appeared near the
/// gesture); a standing note stays silent.
#[component]
pub fn Note(
    kind: NoteKind,
    #[prop(optional, into)] title: Option<TextProp>,
    #[prop(optional)] alert: bool,
    children: Children,
) -> impl IntoView {
    let (class, glyph) = match kind {
        NoteKind::Info => ("note note--info", I::Info),
        NoteKind::Warning => ("note note--alerte", I::Warning),
        NoteKind::Error => ("note note--erreur", I::Warning),
    };
    view! {
        <div class=class role=alert.then_some("alert")>
            {icon(glyph)}
            <div class="note__corps">
                {title.map(|title| view! { <p class="note__titre">{text(&title)}</p> })}
                {children()}
            </div>
        </div>
    }
}

// ---------------------------------------------------------------- keys

/// `Ctrl + Shift + P` as key caps.
#[component]
pub fn KeyCombo(#[prop(into)] keys: Signal<String>) -> impl IntoView {
    view! {
        <span class="kbd-combo">
            {move || {
                keys.get()
                    .split(" + ")
                    .filter(|k| !k.trim().is_empty())
                    .enumerate()
                    .map(|(i, key)| {
                        view! {
                            {(i > 0).then(|| view! { <span class="kbd-combo__plus" aria-hidden="true">"+"</span> })}
                            <kbd>{key.trim().to_owned()}</kbd>
                        }
                    })
                    .collect_view()
            }}
        </span>
    }
}
