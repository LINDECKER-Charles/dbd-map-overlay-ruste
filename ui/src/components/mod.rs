//! Building blocks shared by the views. Each brick exists once: views never
//! draw their own dialog, switch or slider.

mod controls;
mod dialog;
mod media;

pub use controls::{KeyCombo, Note, NoteKind, Segments, Slider, Switch};
pub use dialog::Dialog;
pub use media::MapThumb;

use std::cell::Cell;

thread_local! {
    static NEXT_ID: Cell<u32> = const { Cell::new(0) };
}

/// Unique element id, for `aria-labelledby` / `aria-describedby` pairs.
pub fn next_id(prefix: &str) -> String {
    NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        format!("{prefix}-{id}")
    })
}
