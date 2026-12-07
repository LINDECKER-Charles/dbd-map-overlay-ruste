//! Regions read by OCR, as fractions of the game frame.
//!
//! The `1.0 - x` forms are kept verbatim: `1.0 - 0.9` is `0.09999999999999998`
//! and pixel rounding at some resolutions depends on it.

use crate::frame::Roi;

/// Where the loading intro prints the map and realm names. 85 % wide: a
/// narrower crop clips long titles that wrap at high UI Scale.
pub const MAP_NAME_ROI: Roi = Roi::new(0.0, 0.65, 0.85, 0.30);

/// Bottom-right corner, where "CONTINUE" renders on every post-match page.
pub const ENDGAME_ROI: Roi = Roi::new(0.75, 0.90, 1.0 - 0.75, 1.0 - 0.90);

/// Lobby roster, top-right. Starts right of an in-scene nameplate; ends at 45 %
/// of the height since a full loadout pushes the roster down to about 39 %.
pub const LOBBY_ROI: Roi = Roi::new(0.85, 0.0, 1.0 - 0.85, 0.45);
