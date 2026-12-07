//! Pure domain of DBD Map Overlay: map names and matching, catalogue search,
//! overlay geometry, settings and hotkey models, and the IPC contracts shared
//! by the Tauri backend and the Leptos UI. No I/O; builds for `wasm32`.
//!
//! Reference behaviour: `docs/upstream/domaine.md`.

pub mod assets;
pub mod catalog;
pub mod game_names;
pub mod hotkeys;
pub mod ipc;
pub mod matcher;
pub mod names;
pub mod overlay;
pub mod path;
pub mod realms;
pub mod settings;

pub use catalog::{Catalog, MapEntry, MapSource};
pub use matcher::{CreatorFallback, PathLookup, find_closest_map_match};
pub use names::{canonical_map_name, fold_name, levenshtein};
pub use path::{MapPath, logical_map_key_from_path, parse_map_path};
pub use settings::{SettingChange, Settings};
