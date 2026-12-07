//! I/O services behind the Tauri shell, free of any Tauri dependency so they
//! can be tested on their own: lobby API with its proof of work, map catalogue
//! sync, remote documentation and Stream Deck page generation.
//!
//! Reference behaviour: `docs/upstream/shell.md` §7 and §9.

pub mod docs;
pub mod fs;
pub mod http;
pub mod lobby;
pub mod photo_sync;
pub mod streamdeck;
