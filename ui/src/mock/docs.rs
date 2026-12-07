//! Sample documentation pages, shaped like the sanitised HTML the backend
//! renders from the upstream Markdown.

use dbd_core::ipc::DocPage;

pub fn page(page: DocPage) -> &'static str {
    match page {
        DocPage::Faq => {
            r#"<h2>The map does not show over the game</h2>
<p>Dead by Daylight must run in <strong>Windowed</strong> or <strong>Borderless</strong> mode. In exclusive fullscreen, no window can be drawn over the game.</p>
<h2>Detection never finds the map</h2>
<ol><li>Pick the language the game runs in, under Settings → Detection.</li><li>Keep the game visible while the loading screen shows the map name.</li><li>Try the keybind mode and press <code>F8</code> on the loading screen.</li></ol>
<h2>Where are the maps stored?</h2>
<p>In the app data folder. See the <a href="https://github.com/LucaFontanot/dbd-map-overlay#readme">README</a> for the exact path on each system.</p>"#
        }
        DocPage::Changelog => {
            r"<h2>2.4.0</h2>
<ul><li>Keybind detection mode, with a configurable key.</li><li>Preferred creator for detected maps.</li><li>End of match detection (optional).</li></ul>
<h2>2.3.2</h2>
<ul><li>Fixed the overlay position on secondary monitors.</li><li>Faster thumbnails.</li></ul>"
        }
        DocPage::Credits => {
            r#"<h2>Map creators</h2>
<p>Callout maps are drawn by community artists and shared with their permission: <a href="https://github.com/LucaFontanot/dbd-map-overlay">see the repository</a> for each creator's links.</p>
<h2>Contributors</h2>
<p>Thanks to everyone who reported bugs, translated or sent pull requests.</p>"#
        }
        DocPage::Privacy => {
            r"<h2>What the app sends</h2>
<p>The map list is downloaded from GitHub. Lobby codes and the map you share go to the lobby server, nothing else.</p>
<h2>What stays on your computer</h2>
<p>Settings, custom maps, hotkeys and the debug log. Screen captures used for detection are never saved or sent.</p>"
        }
    }
}
