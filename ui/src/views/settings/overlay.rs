use std::time::Duration;

use dbd_core::ipc::cmd;
use dbd_core::overlay::{Corner, Placement, Rect, rotated_size};
use dbd_core::settings::{OPACITY_RANGE, SIZE_RANGE, SettingChange};
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::setting;
use crate::actions::{send_toggle, set_setting};
use crate::components::{Note, NoteKind, Segments, Slider, Switch};
use crate::i18n::{Strings, t};
use crate::icons::{I, icon};
use crate::state::store;

const SEND_EVERY_MS: u64 = 60;
const ROTATIONS: [f64; 4] = [0.0, 90.0, 180.0, 270.0];
const FALLBACK_SCREEN: (f64, f64) = (1920.0, 1080.0);

fn corner_label(corner: Corner, t: &Strings) -> &'static str {
    match corner {
        Corner::TopLeft => t.corner_tl,
        Corner::TopRight => t.corner_tr,
        Corner::BottomLeft => t.corner_bl,
        Corner::BottomRight => t.corner_br,
    }
}

fn corner_icon(corner: Corner) -> I {
    match corner {
        Corner::TopLeft => I::CornerTl,
        Corner::TopRight => I::CornerTr,
        Corner::BottomLeft => I::CornerBl,
        Corner::BottomRight => I::CornerBr,
    }
}

/// Sends the glides at most every [`SEND_EVERY_MS`] while the map is dragged.
#[derive(Clone, Copy)]
struct GlideSender {
    armed: StoredValue<bool>,
    latest: StoredValue<Option<(f64, f64)>>,
}

impl GlideSender {
    fn new() -> Self {
        Self {
            armed: StoredValue::new(false),
            latest: StoredValue::new(None),
        }
    }

    fn push(self, glide: (f64, f64)) {
        self.latest.set_value(Some(glide));
        if self.armed.get_value() {
            return;
        }
        self.armed.set_value(true);
        self.flush();
        set_timeout(
            move || {
                self.armed.set_value(false);
                self.flush();
            },
            Duration::from_millis(SEND_EVERY_MS),
        );
    }

    fn flush(self) {
        if let Some((x, y)) = self.latest.get_value() {
            self.latest.set_value(None);
            set_setting(SettingChange::GlideX(Some(x)));
            set_setting(SettingChange::GlideY(Some(y)));
        }
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[component]
pub fn Overlay() -> impl IntoView {
    let store = store();
    let monitor = setting(|s| s.monitor);
    let size = setting(|s| f64::from(s.size));
    let opacity = setting(|s| s.opacity * 100.0);
    let rotation = setting(|s| s.rotation);
    let draggable = setting(|s| s.draggable);
    let hidden = setting(|s| s.hide_overlay);
    let placement = Memo::new(move |_| {
        store.settings.with(|s| {
            s.as_ref().map_or(
                Placement {
                    corner: Corner::TopLeft,
                    glide_x: None,
                    glide_y: None,
                },
                |s| Placement {
                    corner: s.position,
                    glide_x: s.glide_x,
                    glide_y: s.glide_y,
                },
            )
        })
    });
    let positioning = Memo::new(move |_| store.player.with(|p| p.positioning));
    let wayland = Memo::new(move |_| store.info.with(|i| i.as_ref().is_some_and(|i| i.wayland)));

    // The overlay shows a sample map while this tab is on screen.
    Effect::new(move |_| send_toggle(cmd::SET_PREVIEW, store.page_visible.get()));
    on_cleanup(move || {
        send_toggle(cmd::SET_PREVIEW, false);
        if positioning.get_untracked() {
            send_toggle(cmd::SET_POSITIONING, false);
        }
    });

    let displays = move || {
        let t = t();
        let list = store.displays.get();
        if list.is_empty() {
            return view! { <option value="0">{t.monitor_fallback}</option> }.into_any();
        }
        list.into_iter()
            .map(|d| {
                let mut label = (t.monitor_name)(d.index, d.width, d.height);
                if let Some(name) = d.name {
                    label = format!("{label}, {name}");
                }
                view! {
                    <option value=d.index.to_string() selected=move || monitor.get() == d.index>
                        {label}
                    </option>
                }
            })
            .collect_view()
            .into_any()
    };

    view! {
        <div class="reglages">
            <Note kind=NoteKind::Info>
                <p>{move || t().overlay_preview_note}</p>
            </Note>
            <section class="reglages__groupe" aria-labelledby="overlay-affichage">
                <h2 class="reglages__titre" id="overlay-affichage">{move || t().display_title}</h2>
                <div class="reglages__deux">
                    <label class="champ">
                        <span class="champ__libelle">{move || t().monitor_label}</span>
                        <select
                            class="liste"
                            prop:value=move || monitor.get().to_string()
                            on:change=move |ev| {
                                if let Ok(index) = event_target_value(&ev).parse() {
                                    set_setting(SettingChange::Monitor(index));
                                }
                            }
                        >
                            {displays}
                        </select>
                    </label>
                    <div class="champ">
                        <span class="champ__libelle" id="overlay-rotation">{move || t().rotation_label}</span>
                        <Segments
                            label=move || t().rotation_label
                            labelled_by="overlay-rotation".to_owned()
                            options=ROTATIONS.iter().map(|r| (*r, format!("{r:.0}°").into())).collect()
                            value=rotation
                            on_change=Callback::new(|r| set_setting(SettingChange::Rotation(r)))
                        />
                        <p class="champ__aide">{move || t().rotation_help}</p>
                    </div>
                    <Slider
                        label=move || t().size_label
                        min=f64::from(*SIZE_RANGE.start())
                        max=f64::from(*SIZE_RANGE.end())
                        step=10.0
                        value=size
                        format=|v| format!("{v:.0} px")
                        on_change=Callback::new(|v: f64| set_setting(SettingChange::Size(v.round() as u32)))
                    />
                    <Slider
                        label=move || t().opacity_label
                        min=OPACITY_RANGE.start() * 100.0
                        max=OPACITY_RANGE.end() * 100.0
                        step=5.0
                        value=opacity
                        format=|v| format!("{v:.0} %")
                        on_change=Callback::new(|v: f64| set_setting(SettingChange::Opacity(round1(v) / 100.0)))
                    />
                </div>
                <Switch
                    label=move || t().hide_overlay_label
                    help=move || t().hide_overlay_help
                    checked=hidden
                    on_change=Callback::new(|on| set_setting(SettingChange::HideOverlay(on)))
                />
            </section>
            <section class="reglages__groupe" aria-labelledby="overlay-position">
                <h2 class="reglages__titre" id="overlay-position">{move || t().position_title}</h2>
                <Switch
                    label=move || t().drag_label
                    help=move || t().drag_help
                    checked=draggable
                    on_change=Callback::new(|on| set_setting(SettingChange::Draggable(on)))
                />
                <Show when=move || draggable.get() && wayland.get()>
                    <Note kind=NoteKind::Warning alert=true>
                        <p>{move || t().wayland_warning}</p>
                    </Note>
                </Show>
                <Show
                    when=move || draggable.get()
                    fallback=move || view! { <PositionEditor placement=placement size=size rotation=rotation /> }
                >
                    <div class="ligne-action">
                        <div class="ligne-action__texte">
                            <p>{move || t().position_locked}</p>
                            <p class="champ__aide">{move || t().positioning_help}</p>
                            <Show when=move || positioning.get()>
                                <p class="champ__aide">{icon(I::Warning)} " " {move || t().positioning_warning}</p>
                            </Show>
                        </div>
                        <button
                            type="button"
                            class=move || if positioning.get() { "btn btn--principal" } else { "btn btn--secondaire" }
                            aria-pressed=move || positioning.get().to_string()
                            on:click=move |_| send_toggle(cmd::SET_POSITIONING, !positioning.get_untracked())
                        >
                            {move || if positioning.get() { t().positioning_stop } else { t().positioning_start }}
                        </button>
                    </div>
                </Show>
            </section>
        </div>
    }
}

/// Corner presets, a miniature of the screen where the map can be dragged,
/// and one slider per axis.
#[component]
fn PositionEditor(placement: Memo<Placement>, size: Signal<f64>, rotation: Signal<f64>) -> impl IntoView {
    let store = store();
    let screen = Memo::new(move |_| {
        let index = store.settings.with(|s| s.as_ref().map_or(0, |s| s.monitor));
        store.displays.with(|list| {
            list.iter()
                .find(|d| d.index == index)
                .or_else(|| list.first())
                .map_or(FALLBACK_SCREEN, |d| {
                    // The overlay size is in logical pixels; displays report physical ones.
                    let scale = if d.scale_factor > 0.0 { d.scale_factor } else { 1.0 };
                    (f64::from(d.width) / scale, f64::from(d.height) / scale)
                })
        })
    });
    // Local glides while dragging; snapshots are ignored until release.
    let dragging = RwSignal::new(None::<(f64, f64)>);
    let sender = GlideSender::new();
    let glides = Memo::new(move |_| {
        dragging.get().unwrap_or_else(|| {
            let p = placement.get();
            let (px, py) = p.corner.glide();
            (p.glide_x.unwrap_or(px), p.glide_y.unwrap_or(py))
        })
    });
    let map_box = Memo::new(move |_| {
        let (sw, sh) = screen.get();
        let s = size.get();
        let rotated = rotated_size(s, s, rotation.get());
        let (w, h) = (f64::from(rotated.width), f64::from(rotated.height));
        let (gx, gy) = glides.get();
        let point = Placement {
            corner: Corner::TopLeft,
            glide_x: Some(gx),
            glide_y: Some(gy),
        }
        .position(
            Rect {
                x: 0.0,
                y: 0.0,
                width: sw,
                height: sh,
            },
            rotated,
        );
        let pct = |v: f64, of: f64| (v / of * 100.0).clamp(0.0, 100.0);
        (pct(point.x as f64, sw), pct(point.y as f64, sh), pct(w, sw), pct(h, sh))
    });

    let pick_corner = move |corner: Corner| {
        let (gx, gy) = corner.glide();
        set_setting(SettingChange::Position(corner));
        set_setting(SettingChange::GlideX(Some(gx)));
        set_setting(SettingChange::GlideY(Some(gy)));
    };
    let current_corner = Signal::derive(move || {
        let (gx, gy) = glides.get();
        [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ]
        .into_iter()
        .find(|c| c.glide() == (gx, gy))
        .unwrap_or(placement.get().corner)
    });

    let glide_from_pointer = move |ev: &web_sys::PointerEvent| -> Option<(f64, f64)> {
        let screen_el = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())?;
        let rect = screen_el.get_bounding_client_rect();
        let (_, _, bw, bh) = map_box.get_untracked();
        let free_w = rect.width() * (1.0 - bw / 100.0);
        let free_h = rect.height() * (1.0 - bh / 100.0);
        let x = f64::from(ev.client_x()) - rect.left() - rect.width() * bw / 200.0;
        let y = f64::from(ev.client_y()) - rect.top() - rect.height() * bh / 200.0;
        let g = |v: f64, free: f64| {
            if free <= 0.0 {
                0.0
            } else {
                round1((v / free * 100.0).clamp(0.0, 100.0))
            }
        };
        Some((g(x, free_w), g(y, free_h)))
    };
    let on_down = move |ev: web_sys::PointerEvent| {
        if ev.button() != 0 {
            return;
        }
        if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
            let _ = el.set_pointer_capture(ev.pointer_id());
        }
        if let Some(g) = glide_from_pointer(&ev) {
            dragging.set(Some(g));
            sender.push(g);
        }
    };
    let on_move = move |ev: web_sys::PointerEvent| {
        if dragging.get_untracked().is_none() {
            return;
        }
        if let Some(g) = glide_from_pointer(&ev) {
            dragging.set(Some(g));
            sender.push(g);
        }
    };
    let on_up = move |_: web_sys::PointerEvent| {
        if dragging.get_untracked().is_some() {
            sender.flush();
            dragging.set(None);
        }
    };
    let on_key = move |ev: leptos::ev::KeyboardEvent| {
        let step = if ev.shift_key() { 10.0 } else { 1.0 };
        let (dx, dy) = match ev.key().as_str() {
            "ArrowLeft" => (-step, 0.0),
            "ArrowRight" => (step, 0.0),
            "ArrowUp" => (0.0, -step),
            "ArrowDown" => (0.0, step),
            _ => return,
        };
        ev.prevent_default();
        let (gx, gy) = glides.get_untracked();
        sender.push(((gx + dx).clamp(0.0, 100.0), (gy + dy).clamp(0.0, 100.0)));
    };

    let corners = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];
    view! {
        <div class="position">
            <div class="champ">
                <span class="champ__libelle" id="ecran-libelle">{move || t().screen_map_label}</span>
                <div
                    class="ecran"
                    style=move || {
                        let (w, h) = screen.get();
                        format!("aspect-ratio: {w} / {h}")
                    }
                    on:pointerdown=on_down
                    on:pointermove=on_move
                    on:pointerup=on_up
                    on:pointercancel=on_up
                >
                    <div
                        class="ecran__map"
                        tabindex="0"
                        role="group"
                        aria-labelledby="ecran-libelle"
                        aria-describedby="ecran-aide"
                        aria-roledescription=move || t().screen_map_label
                        style=move || {
                            let (x, y, w, h) = map_box.get();
                            format!("left: {x:.2}%; top: {y:.2}%; width: {w:.2}%; height: {h:.2}%")
                        }
                        on:keydown=on_key
                    >
                        {icon(I::Map)}
                    </div>
                    <span class="ecran__legende" aria-hidden="true">
                        {move || {
                            let (w, h) = screen.get();
                            format!("{w:.0} × {h:.0}")
                        }}
                    </span>
                </div>
                <p class="champ__aide" id="ecran-aide">{move || t().position_help}</p>
            </div>
            <div class="reglages__pile">
                <div class="champ">
                    <span class="champ__libelle" id="coin-libelle">{move || t().corner_label}</span>
                    <div class="segments coins" role="group" aria-labelledby="coin-libelle">
                        {corners
                            .into_iter()
                            .map(|corner| {
                                let selected = move || current_corner.get() == corner;
                                view! {
                                    <button
                                        type="button"
                                        class="segments__opt"
                                        aria-pressed=move || selected().to_string()
                                        on:click=move |_| pick_corner(corner)
                                    >
                                        {icon(corner_icon(corner))}
                                        {move || corner_label(corner, t())}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>
                </div>
                <Slider
                    label=move || t().horizontal_label
                    min=0.0
                    max=100.0
                    step=1.0
                    value=Signal::derive(move || glides.get().0)
                    format=|v| format!("{v:.0} %")
                    on_change=Callback::new(|v| set_setting(SettingChange::GlideX(Some(v))))
                />
                <Slider
                    label=move || t().vertical_label
                    min=0.0
                    max=100.0
                    step=1.0
                    value=Signal::derive(move || glides.get().1)
                    format=|v| format!("{v:.0} %")
                    on_change=Callback::new(|v| set_setting(SettingChange::GlideY(Some(v))))
                />
            </div>
        </div>
    }
}
