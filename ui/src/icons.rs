//! Interface glyphs: 24-unit stroked SVG, square caps, `currentColor`.
//! Always decorative; the control next to them carries the name.

use leptos::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I {
    Maps,
    Lobby,
    Custom,
    Settings,
    Help,
    News,
    Info,
    Shield,
    External,
    Search,
    Close,
    Eye,
    EyeOff,
    Copy,
    Trash,
    Upload,
    Refresh,
    Check,
    Warning,
    Broadcast,
    Plus,
    Folder,
    Map,
    Image,
    Keyboard,
    Download,
    CornerTl,
    CornerTr,
    CornerBl,
    CornerBr,
}

impl I {
    fn markup(self) -> &'static str {
        match self {
            Self::Maps => r#"<path d="M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z"/>"#,
            Self::Lobby => {
                r#"<circle cx="9" cy="7.5" r="3.5"/><path d="M2.5 20v-1.5A5.5 5.5 0 0 1 8 13h2a5.5 5.5 0 0 1 5.5 5.5V20M15.5 4.3a3.5 3.5 0 0 1 0 6.4M18.5 13.6a5.5 5.5 0 0 1 3 4.9V20"/>"#
            }
            Self::Custom => r#"<path d="M21 13v7H3V4h9M3 16l5-5 5 5 3-3 5 5M17.5 2.5v7M14 6h7"/>"#,
            Self::Settings => r#"<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1M15 4v4M9 10v4M17 16v4"/>"#,
            Self::Help => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.4 2.3c-.6.3-.9.9-.9 1.5V14M12 17v.6"/>"#
            }
            Self::News => r#"<path d="M12 3l2.2 6.6H21l-5.5 4 2.1 6.7L12 16.3l-5.6 4 2.1-6.7-5.5-4h6.8z"/>"#,
            Self::Info => r#"<circle cx="12" cy="12" r="9"/><path d="M12 10.5V17M12 7v.6"/>"#,
            Self::Shield => r#"<path d="M12 3l8 3v6c0 4.5-3.4 8.2-8 9-4.6-.8-8-4.5-8-9V6z"/>"#,
            Self::External => r#"<path d="M14 4h6v6M20 4l-9 9M18 14v6H4V6h6"/>"#,
            Self::Search => r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21"/>"#,
            Self::Close => r#"<path d="M5 5l14 14M19 5L5 19"/>"#,
            Self::Eye => {
                r#"<path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>"#
            }
            Self::EyeOff => {
                r#"<path d="M3 3l18 18M10.6 5.1A9.8 9.8 0 0 1 12 5c6.4 0 10 7 10 7a17 17 0 0 1-3.2 4.1M6.6 6.6A17.5 17.5 0 0 0 2 12s3.6 7 10 7a9.6 9.6 0 0 0 5.4-1.6M9.9 9.9a3 3 0 0 0 4.2 4.2"/>"#
            }
            Self::Copy => r#"<path d="M8 8h12v12H8zM16 8V4H4v12h4"/>"#,
            Self::Trash => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6"/>"#,
            Self::Upload => r#"<path d="M12 16V4M7 9l5-5 5 5M4 15v5h16v-5"/>"#,
            Self::Refresh => r#"<path d="M20 11a8 8 0 0 0-14.6-4.5M4 3v4h4M4 13a8 8 0 0 0 14.6 4.5M20 21v-4h-4"/>"#,
            Self::Check => r#"<path d="M4 12.5l5 5L20 6.5"/>"#,
            Self::Warning => r#"<path d="M12 3l10 18H2zM12 10v5M12 17.5v.6"/>"#,
            Self::Broadcast => {
                r#"<circle cx="12" cy="12" r="2"/><path d="M7.8 16.2a6 6 0 0 1 0-8.4M16.2 7.8a6 6 0 0 1 0 8.4M4.9 19.1a10 10 0 0 1 0-14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>"#
            }
            Self::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
            Self::Folder => r#"<path d="M3 5h7l2 2h9v12H3z"/>"#,
            Self::Map => r#"<path d="M3 6l6-2 6 2 6-2v14l-6 2-6-2-6 2zM9 4v14M15 6v14"/>"#,
            Self::Image => r#"<path d="M3 4h18v16H3zM3 16l5-5 4 4 3-3 6 6"/><circle cx="15.5" cy="8.5" r="1.5"/>"#,
            Self::Keyboard => r#"<path d="M2 6h20v12H2zM6 10h1M10 10h1M14 10h1M18 10h1M7 14h10"/>"#,
            Self::Download => r#"<path d="M12 4v12M7 11l5 5 5-5M4 20h16"/>"#,
            Self::CornerTl => {
                r#"<path d="M4 4h16v16H4z" stroke-opacity=".35"/><path d="M4 4h7v7H4z" fill="currentColor"/>"#
            }
            Self::CornerTr => {
                r#"<path d="M4 4h16v16H4z" stroke-opacity=".35"/><path d="M13 4h7v7h-7z" fill="currentColor"/>"#
            }
            Self::CornerBl => {
                r#"<path d="M4 4h16v16H4z" stroke-opacity=".35"/><path d="M4 13h7v7H4z" fill="currentColor"/>"#
            }
            Self::CornerBr => {
                r#"<path d="M4 4h16v16H4z" stroke-opacity=".35"/><path d="M13 13h7v7h-7z" fill="currentColor"/>"#
            }
        }
    }
}

pub fn icon(name: I) -> impl IntoView {
    view! { <svg class="icone" viewBox="0 0 24 24" aria-hidden="true" focusable="false" inner_html=name.markup()></svg> }
}

pub fn icon20(name: I) -> impl IntoView {
    view! {
        <svg class="icone icone--20" viewBox="0 0 24 24" aria-hidden="true" focusable="false" inner_html=name.markup()></svg>
    }
}
