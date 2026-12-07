//! Main window of DBD Map Overlay: Leptos CSR, talking to the Tauri backend
//! through the contract of `dbd_core::ipc`. In debug builds without Tauri a
//! simulated backend answers instead, so the UI can be developed in a browser.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Leptos components and callbacks take their props by value"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a component is one declarative view tree; splitting it by line count scatters the markup"
)]

mod actions;
mod components;
mod format;
mod i18n;
mod icons;
mod ipc;
mod logbook;
#[cfg(debug_assertions)]
mod mock;
mod route;
mod state;
mod views;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(views::app::App);
}
