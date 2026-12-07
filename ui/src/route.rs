//! Hash routing: `#/maps`, `#/settings/overlay`, `#/doc/faq`… The query part
//! of the hash (`#/maps?q=coal`) carries view parameters.

use dbd_core::ipc::DocPage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Overlay,
    Hotkeys,
    Detection,
    StreamDeck,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Overlay,
        Self::Hotkeys,
        Self::Detection,
        Self::StreamDeck,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Overlay => "overlay",
            Self::Hotkeys => "hotkeys",
            Self::Detection => "detection",
            Self::StreamDeck => "streamdeck",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.slug() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Maps,
    Lobby,
    Custom,
    Settings(SettingsTab),
    Doc(DocPage),
}

pub fn doc_slug(page: DocPage) -> &'static str {
    match page {
        DocPage::Faq => "faq",
        DocPage::Changelog => "changelog",
        DocPage::Credits => "credits",
        DocPage::Privacy => "privacy",
    }
}

impl Route {
    pub fn parse(hash: &str) -> Self {
        let path = hash.trim_start_matches('#').split('?').next().unwrap_or_default();
        let mut parts = path.trim_matches('/').split('/');
        match (parts.next(), parts.next()) {
            (Some("lobby"), _) => Self::Lobby,
            (Some("custom"), _) => Self::Custom,
            (Some("settings"), tab) => Self::Settings(tab.and_then(SettingsTab::parse).unwrap_or_default()),
            (Some("doc"), Some(page)) => [DocPage::Faq, DocPage::Changelog, DocPage::Credits, DocPage::Privacy]
                .into_iter()
                .find(|p| doc_slug(*p) == page)
                .map_or(Self::Maps, Self::Doc),
            _ => Self::Maps,
        }
    }

    pub fn href(self) -> String {
        match self {
            Self::Maps => "#/maps".to_owned(),
            Self::Lobby => "#/lobby".to_owned(),
            Self::Custom => "#/custom".to_owned(),
            Self::Settings(tab) => format!("#/settings/{}", tab.slug()),
            Self::Doc(page) => format!("#/doc/{}", doc_slug(page)),
        }
    }

    /// Top-level section, for the navigation highlight.
    pub fn section(self) -> Self {
        match self {
            Self::Settings(_) => Self::Settings(SettingsTab::General),
            other => other,
        }
    }
}

/// Value of a parameter in the query part of the hash.
pub fn hash_param(name: &str) -> Option<String> {
    let hash = web_sys::window()?.location().hash().ok()?;
    let query = hash.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| {
            js_sys::decode_uri_component(value)
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| value.to_owned())
        })
    })
}

pub fn navigate(route: Route) {
    if let Some(window) = web_sys::window() {
        let _ = window.location().set_hash(&route.href());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_round_trip() {
        for route in [
            Route::Maps,
            Route::Lobby,
            Route::Custom,
            Route::Settings(SettingsTab::Hotkeys),
            Route::Doc(DocPage::Privacy),
        ] {
            assert_eq!(Route::parse(&route.href()), route);
        }
        assert_eq!(
            Route::parse("#/settings/overlay?mock=empty"),
            Route::Settings(SettingsTab::Overlay)
        );
        assert_eq!(Route::parse(""), Route::Maps);
        assert_eq!(Route::parse("#/nope"), Route::Maps);
    }
}
