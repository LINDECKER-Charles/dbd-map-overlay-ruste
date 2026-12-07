//! StreamController (Linux Stream Deck app) page generator. The UI only
//! collects options; paths, file names and the shell command embedded in each
//! button are built and checked here.
//!
//! Reference behaviour: `docs/upstream/shell.md` §9.

use std::io;
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const DEFAULT_COMMAND_PREFIX: &str = "dbd-map-tool";
const MIN_BUTTONS: u32 = 4;
const MAX_BUTTONS: u32 = 64;
const MAIN_PAGE: &str = "DeadByDaylight.json";
const FLATPAK_APP_ID: &str = "com.core447.StreamController";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallType {
    Flatpak,
    System,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeckRequest {
    pub install_type: InstallType,
    /// Required for [`InstallType::System`]: must be one of the allowed directories.
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
    pub button_count: u32,
    #[serde(default)]
    pub command_prefix: Option<String>,
    pub creator: String,
    /// Realm name to map file names (extension included).
    pub realms: IndexMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeckResult {
    pub pages: usize,
    pub dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum StreamDeckError {
    #[error("The button count must be between 4 and 64.")]
    ButtonCount,
    #[error("The command prefix must not contain \" ` $ or \\")]
    CommandPrefix,
    #[error("Invalid creator.")]
    Creator,
    #[error("Pick the output directory with the Browse button first.")]
    OutputDir,
    #[error("No maps found for the selected creator.")]
    NoMaps,
    #[error("Refusing to write {0}")]
    UnsafeTarget(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Characters that stay special inside a double-quoted shell word. Values
/// containing them are refused rather than escaped: map keys come from file
/// names and the remote catalogue and must never reach a shell unquoted.
pub fn is_shell_safe(value: &str) -> bool {
    !value.is_empty() && !value.contains(['"', '`', '$', '\\'])
}

/// Realm names become page file names.
fn is_safe_file_stem(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 120 && !value.contains(['/', '\\', '\0']) && !value.starts_with('.')
}

pub fn flatpak_data_dir(home: &Path) -> PathBuf {
    home.join(".var").join("app").join(FLATPAK_APP_ID).join("data")
}

/// Lexical `path.resolve`: absolute, with `.` and `..` folded away.
fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Where StreamController keeps its data for this request.
///
/// `allowed_dirs` are the directories the user picked through the app's own
/// dialog; anything else is refused for [`InstallType::System`].
pub fn resolve_data_dir(
    request: &StreamDeckRequest,
    allowed_dirs: &[PathBuf],
    home: &Path,
) -> Result<PathBuf, StreamDeckError> {
    match (request.install_type, request.output_dir.as_deref()) {
        (InstallType::Flatpak, _) => Ok(flatpak_data_dir(home)),
        (InstallType::System, Some(dir)) => {
            let dir = resolve(dir);
            allowed_dirs
                .iter()
                .any(|allowed| resolve(allowed) == dir)
                .then_some(dir)
                .ok_or(StreamDeckError::OutputDir)
        }
        (InstallType::System, None) => Err(StreamDeckError::OutputDir),
    }
}

/// Drops unsafe realms and maps silently; keeps realms with at least one map.
pub fn sanitize_realms(input: &IndexMap<String, Vec<String>>) -> IndexMap<String, Vec<String>> {
    input
        .iter()
        .filter(|(realm, _)| is_safe_file_stem(realm) && is_shell_safe(realm))
        .filter_map(|(realm, maps)| {
            let safe: Vec<String> = maps
                .iter()
                .filter(|name| is_shell_safe(name) && !name.contains('/'))
                .cloned()
                .collect();
            (!safe.is_empty()).then(|| (realm.clone(), safe))
        })
        .collect()
}

/// Inputs of [`build_pages`], already validated.
#[derive(Debug, Clone, Copy)]
pub struct PageSpec<'a> {
    pub button_count: u32,
    pub command_prefix: &'a str,
    pub creator: &'a str,
    pub realms: &'a IndexMap<String, Vec<String>>,
}

/// `Map One.png` becomes top `Map`, center `One`; three or more words split
/// into top / middle / bottom.
fn create_labels(text: &str) -> Value {
    let stem = match text.rfind('.') {
        Some(dot) if dot + 1 < text.len() && !text[dot..].contains('/') => &text[..dot],
        _ => text,
    };
    let words: Vec<&str> = stem.split(' ').collect();
    match words.as_slice() {
        [only] => json!({ "center": { "text": only } }),
        [top, center] => json!({ "top": { "text": top }, "center": { "text": center } }),
        [top, middle @ .., bottom] => json!({
            "top": { "text": top },
            "center": { "text": middle.join(" ") },
            "bottom": { "text": bottom },
        }),
        [] => unreachable!("str::split always yields at least one item"),
    }
}

struct Builder<'a, P, I> {
    cols: u32,
    page_path: P,
    icon_path: I,
    spec: PageSpec<'a>,
}

impl<P: Fn(&str) -> String, I: Fn(&str) -> String> Builder<'_, P, I> {
    /// Linear index to `"<col>x<row>"` on a roughly square grid.
    fn position(&self, index: u32) -> String {
        format!("{}x{}", index % self.cols, index / self.cols)
    }

    fn change_page(&self, target: &str) -> Value {
        json!({
            "id": "com_core447_DeckPlugin::ChangePage",
            "settings": { "selected_page": (self.page_path)(target), "deck_number": null },
        })
    }

    fn nav_button(&self, icon: &str, target: &str) -> Value {
        json!({ "states": { "0": {
            "media": { "path": (self.icon_path)(icon) },
            "actions": [self.change_page(target)],
            "image-control-action": 0,
            "label-control-actions": [0, 0, 0],
            "background-control-action": 0,
        } } })
    }

    fn label_button(label: &str, action: &Value) -> Value {
        json!({ "states": { "0": {
            "labels": create_labels(label),
            "actions": [action],
            "image-control-action": null,
            "label-control-actions": [0, 0, 0],
            "background-control-action": 0,
            "media": { "path": null },
        } } })
    }

    fn run_command(&self, realm: &str, map: &str) -> Value {
        let PageSpec {
            command_prefix,
            creator,
            ..
        } = self.spec;
        json!({
            "id": "com_core447_OSPlugin::RunCommand",
            "settings": { "command": format!("\"{command_prefix}\" show-map=\"{creator}/{realm}/{map}\"") },
        })
    }

    fn main_pages(&self, pages: &mut Vec<(String, Value)>) {
        let n = self.spec.button_count;
        let per_page = (n - 2) as usize;
        let realms: Vec<&String> = self.spec.realms.keys().collect();
        let page_count = realms.len().div_ceil(per_page);
        let file = |page: usize| {
            if page == 0 {
                MAIN_PAGE.to_owned()
            } else {
                format!("DeadByDaylight_page{}.json", page + 1)
            }
        };
        for page in 0..page_count {
            let mut keys = Map::new();
            for (i, realm) in realms.iter().skip(page * per_page).take(per_page).enumerate() {
                let action = self.change_page(&format!("{realm}_page1.json"));
                keys.insert(self.position(i as u32), Self::label_button(realm, &action));
            }
            if page_count > 1 {
                if page > 0 {
                    keys.insert(self.position(n - 2), self.nav_button("arrow-left.svg", &file(page - 1)));
                }
                if page + 1 < page_count {
                    keys.insert(
                        self.position(n - 1),
                        self.nav_button("arrow-right.svg", &file(page + 1)),
                    );
                }
            }
            pages.push((file(page), json!({ "keys": keys })));
        }
    }

    fn realm_pages(&self, pages: &mut Vec<(String, Value)>) {
        let n = self.spec.button_count;
        let per_page = (n - 3) as usize;
        for (realm, maps) in self.spec.realms {
            let page_count = maps.len().div_ceil(per_page);
            for page in 0..page_count {
                let mut keys = Map::new();
                // The back button always targets the first main page.
                keys.insert(self.position(n - 1), self.nav_button("arrow-left.svg", MAIN_PAGE));
                for (i, map) in maps.iter().skip(page * per_page).take(per_page).enumerate() {
                    keys.insert(
                        self.position(i as u32),
                        Self::label_button(map, &self.run_command(realm, map)),
                    );
                }
                if page_count > 1 {
                    if page > 0 {
                        let target = format!("{realm}_page{page}.json");
                        keys.insert(self.position(n - 3), self.nav_button("arrow-left.svg", &target));
                    }
                    if page + 1 < page_count {
                        let target = format!("{realm}_page{}.json", page + 2);
                        keys.insert(self.position(n - 2), self.nav_button("arrow-right.svg", &target));
                    }
                }
                pages.push((format!("{realm}_page{}.json", page + 1), json!({ "keys": keys })));
            }
        }
    }
}

/// Pure page builder: `(file name, page config)` in generation order, main
/// pages first. `page_path` and `icon_path` turn a file name into the absolute
/// path stored in the page. `spec.button_count` must be within 4..=64.
pub fn build_pages(
    spec: PageSpec<'_>,
    page_path: impl Fn(&str) -> String,
    icon_path: impl Fn(&str) -> String,
) -> Vec<(String, Value)> {
    debug_assert!((MIN_BUTTONS..=MAX_BUTTONS).contains(&spec.button_count));
    let builder = Builder {
        cols: f64::from(spec.button_count).sqrt().ceil() as u32,
        page_path,
        icon_path,
        spec,
    };
    let mut pages = Vec::new();
    builder.main_pages(&mut pages);
    builder.realm_pages(&mut pages);
    pages
}

/// Writes each page (2-space indented JSON) directly under `pages_dir`,
/// refusing any file name that would land elsewhere.
pub async fn write_pages(pages_dir: &Path, pages: &[(String, Value)]) -> Result<(), StreamDeckError> {
    let targets = pages
        .iter()
        .map(|(file, _)| {
            let target = pages_dir.join(file);
            let direct_child = Path::new(file).components().count() == 1
                && target.parent() == Some(pages_dir)
                && matches!(Path::new(file).components().next(), Some(Component::Normal(_)));
            direct_child
                .then_some(target)
                .ok_or_else(|| StreamDeckError::UnsafeTarget(file.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    tokio::fs::create_dir_all(pages_dir).await?;
    for (target, (_, config)) in targets.iter().zip(pages) {
        let json = serde_json::to_vec_pretty(config).map_err(io::Error::other)?;
        tokio::fs::write(target, json).await?;
    }
    Ok(())
}

/// Validates the request, builds the pages and writes them.
///
/// `allowed_dirs`: directories chosen by the user through the app's picker.
/// `home`: the user's home directory (flatpak data lives under it).
pub async fn create(
    request: &StreamDeckRequest,
    allowed_dirs: &[PathBuf],
    home: &Path,
) -> Result<StreamDeckResult, StreamDeckError> {
    if !(MIN_BUTTONS..=MAX_BUTTONS).contains(&request.button_count) {
        return Err(StreamDeckError::ButtonCount);
    }
    let command_prefix = request
        .command_prefix
        .as_deref()
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or(DEFAULT_COMMAND_PREFIX);
    if !is_shell_safe(command_prefix) {
        return Err(StreamDeckError::CommandPrefix);
    }
    if !is_shell_safe(&request.creator) || request.creator.contains('/') {
        return Err(StreamDeckError::Creator);
    }
    let data_dir = resolve_data_dir(request, allowed_dirs, home)?;
    let realms = sanitize_realms(&request.realms);
    if realms.is_empty() {
        return Err(StreamDeckError::NoMaps);
    }

    let pages_dir = data_dir.join("pages");
    let icons_dir = match request.install_type {
        InstallType::Flatpak => data_dir
            .join("icons")
            .join("com_axolotlmaid_FontAwesomeIcons")
            .join("icons")
            .join("white"),
        InstallType::System => data_dir.join("icons").join("white"),
    };
    let pages = build_pages(
        PageSpec {
            button_count: request.button_count,
            command_prefix,
            creator: &request.creator,
            realms: &realms,
        },
        |file| pages_dir.join(file).to_string_lossy().into_owned(),
        |file| icons_dir.join(file).to_string_lossy().into_owned(),
    );
    write_pages(&pages_dir, &pages).await?;
    Ok(StreamDeckResult {
        pages: pages.len(),
        dir: pages_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn realms(entries: &[(&str, &[&str])]) -> IndexMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(realm, maps)| ((*realm).to_owned(), maps.iter().map(|m| (*m).to_owned()).collect()))
            .collect()
    }

    fn build(button_count: u32, realms: &IndexMap<String, Vec<String>>) -> Vec<(String, Value)> {
        build_pages(
            PageSpec {
                button_count,
                command_prefix: "dbd-map-tool",
                creator: "Me",
                realms,
            },
            |f| format!("/p/{f}"),
            |f| format!("/i/{f}"),
        )
    }

    fn page<'a>(pages: &'a [(String, Value)], file: &str) -> &'a Value {
        &pages
            .iter()
            .find(|(name, _)| name == file)
            .unwrap_or_else(|| panic!("no page {file}"))
            .1
    }

    fn state<'a>(page: &'a Value, position: &str) -> &'a Value {
        &page["keys"][position]["states"]["0"]
    }

    fn request(install_type: InstallType) -> StreamDeckRequest {
        StreamDeckRequest {
            install_type,
            output_dir: None,
            button_count: 6,
            command_prefix: None,
            creator: "Me".into(),
            realms: realms(&[("R1", &["Map One.png"])]),
        }
    }

    #[test]
    fn reference_case_matches_the_upstream_test() {
        let input = realms(&[("R1", &["Map One.png"]), ("R2", &["A.png", "B.png", "C.png", "D.png"])]);
        let pages = build(6, &input);
        let mut files: Vec<&str> = pages.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(
            files,
            ["DeadByDaylight.json", "R1_page1.json", "R2_page1.json", "R2_page2.json"]
        );
        files.sort_unstable();

        let r1 = serde_json::to_string(page(&pages, "R1_page1.json")).unwrap();
        assert!(
            r1.contains(r#"\"dbd-map-tool\" show-map=\"Me/R1/Map One.png\""#),
            "{r1}"
        );
        // 6 buttons - 3 reserved = 3 maps per realm page, next arrow on page 1.
        let r2 = serde_json::to_string(page(&pages, "R2_page1.json")).unwrap();
        assert!(r2.contains("/p/R2_page2.json"));
    }

    #[test]
    fn main_page_json_format_is_exact() {
        let pages = build(6, &realms(&[("R1", &["Map One.png"])]));
        assert_eq!(
            page(&pages, "DeadByDaylight.json"),
            &json!({ "keys": { "0x0": { "states": { "0": {
                "labels": { "center": { "text": "R1" } },
                "actions": [{
                    "id": "com_core447_DeckPlugin::ChangePage",
                    "settings": { "selected_page": "/p/R1_page1.json", "deck_number": null },
                }],
                "image-control-action": null,
                "label-control-actions": [0, 0, 0],
                "background-control-action": 0,
                "media": { "path": null },
            } } } } })
        );
        // 6 buttons: 3 columns, back button at the last cell (2x1).
        assert_eq!(
            state(page(&pages, "R1_page1.json"), "2x1"),
            &json!({
                "media": { "path": "/i/arrow-left.svg" },
                "actions": [{
                    "id": "com_core447_DeckPlugin::ChangePage",
                    "settings": { "selected_page": "/p/DeadByDaylight.json", "deck_number": null },
                }],
                "image-control-action": 0,
                "label-control-actions": [0, 0, 0],
                "background-control-action": 0,
            })
        );
        let map = state(page(&pages, "R1_page1.json"), "0x0");
        assert_eq!(
            map["labels"],
            json!({ "top": { "text": "Map" }, "center": { "text": "One" } })
        );
        assert_eq!(map["actions"][0]["id"], "com_core447_OSPlugin::RunCommand");
        assert_eq!(map["media"], json!({ "path": null }));
    }

    #[test]
    fn realm_pages_paginate_with_navigation_cells() {
        // 6 buttons: 3 cols; maps on 0..=2, prev at 3 (0x1), next at 4 (1x1), back at 5 (2x1).
        let pages = build(
            6,
            &realms(&[("R", &["1.png", "2.png", "3.png", "4.png", "5.png", "6.png", "7.png"])]),
        );
        assert_eq!(pages.len(), 1 + 3);
        let first = page(&pages, "R_page1.json");
        assert!(first["keys"]["0x1"].is_null(), "no previous on the first page");
        assert_eq!(
            state(first, "1x1")["actions"][0]["settings"]["selected_page"],
            "/p/R_page2.json"
        );
        let middle = page(&pages, "R_page2.json");
        assert_eq!(
            state(middle, "0x1")["actions"][0]["settings"]["selected_page"],
            "/p/R_page1.json"
        );
        assert_eq!(
            state(middle, "1x1")["actions"][0]["settings"]["selected_page"],
            "/p/R_page3.json"
        );
        let last = page(&pages, "R_page3.json");
        assert!(last["keys"]["1x1"].is_null(), "no next on the last page");
        assert_eq!(
            state(last, "2x1")["actions"][0]["settings"]["selected_page"],
            "/p/DeadByDaylight.json"
        );
        assert_eq!(
            last["keys"].as_object().unwrap().len(),
            1 + 1 + 1,
            "one map, previous, back"
        );
    }

    #[test]
    fn main_pages_paginate_over_realms() {
        // 4 buttons (2x2): 2 realms per main page, prev at 2 (0x1), next at 3 (1x1).
        let input = realms(&[
            ("A", &["m.png"]),
            ("B", &["m.png"]),
            ("C", &["m.png"]),
            ("D", &["m.png"]),
            ("E", &["m.png"]),
        ]);
        let pages = build(4, &input);
        let main: Vec<&str> = pages
            .iter()
            .map(|(f, _)| f.as_str())
            .filter(|f| f.starts_with("DeadByDaylight"))
            .collect();
        assert_eq!(
            main,
            [
                "DeadByDaylight.json",
                "DeadByDaylight_page2.json",
                "DeadByDaylight_page3.json"
            ]
        );
        let first = page(&pages, "DeadByDaylight.json");
        assert!(first["keys"]["0x1"].is_null());
        assert_eq!(
            state(first, "1x1")["actions"][0]["settings"]["selected_page"],
            "/p/DeadByDaylight_page2.json"
        );
        assert_eq!(state(first, "1x1")["media"]["path"], "/i/arrow-right.svg");
        let second = page(&pages, "DeadByDaylight_page2.json");
        assert_eq!(
            state(second, "0x1")["actions"][0]["settings"]["selected_page"],
            "/p/DeadByDaylight.json"
        );
        assert_eq!(state(second, "0x1")["media"]["path"], "/i/arrow-left.svg");
        assert_eq!(
            state(second, "1x1")["actions"][0]["settings"]["selected_page"],
            "/p/DeadByDaylight_page3.json"
        );
        let third = page(&pages, "DeadByDaylight_page3.json");
        assert_eq!(third["keys"].as_object().unwrap().len(), 1 + 1, "realm E and previous");
        assert_eq!(state(third, "0x0")["labels"], json!({ "center": { "text": "E" } }));
        // Realm pages keep the same 4-button layout (1 map, back at 1x1).
        assert_eq!(
            state(page(&pages, "E_page1.json"), "1x1")["media"]["path"],
            "/i/arrow-left.svg"
        );
    }

    #[test]
    fn labels_follow_the_word_count() {
        assert_eq!(
            create_labels("Coal Tower.png"),
            json!({ "top": { "text": "Coal" }, "center": { "text": "Tower" } })
        );
        assert_eq!(create_labels("Solo.png"), json!({ "center": { "text": "Solo" } }));
        assert_eq!(
            create_labels("The Macmillan Estate.png"),
            json!({ "top": { "text": "The" }, "center": { "text": "Macmillan" }, "bottom": { "text": "Estate" } })
        );
        assert_eq!(
            create_labels("Dead Dawg Saloon Of Doom.png")["center"]["text"],
            "Dawg Saloon Of"
        );
        assert_eq!(create_labels("Realm.Name"), json!({ "center": { "text": "Realm" } }));
    }

    #[test]
    fn shell_safety_rejects_metacharacters() {
        assert!(is_shell_safe("Me/Realm/Map.png"));
        for bad in ["a\"b", "a`b", "a$b", "a\\b", ""] {
            assert!(!is_shell_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn realms_are_filtered_silently() {
        let input = realms(&[
            ("Good", &["a.png", "b$.png", "c/d.png"]),
            (".hidden", &["a.png"]),
            ("sl/ash", &["a.png"]),
            ("back\\slash", &["a.png"]),
            ("do$llar", &["a.png"]),
            ("Empty", &["x$.png"]),
        ]);
        assert_eq!(sanitize_realms(&input), realms(&[("Good", &["a.png"])]));
    }

    #[test]
    fn data_dir_rules() {
        let home = Path::new("/home/me");
        let flatpak = resolve_data_dir(&request(InstallType::Flatpak), &[], home).unwrap();
        assert_eq!(flatpak, home.join(".var/app/com.core447.StreamController/data"));

        let allowed = [PathBuf::from("/data/sc")];
        let mut system = request(InstallType::System);
        assert!(matches!(
            resolve_data_dir(&system, &allowed, home),
            Err(StreamDeckError::OutputDir)
        ));
        system.output_dir = Some("/elsewhere".into());
        assert!(matches!(
            resolve_data_dir(&system, &allowed, home),
            Err(StreamDeckError::OutputDir)
        ));
        system.output_dir = Some("/data/sc/../other".into());
        assert!(matches!(
            resolve_data_dir(&system, &allowed, home),
            Err(StreamDeckError::OutputDir)
        ));
        system.output_dir = Some("/data/sc/./".into());
        assert_eq!(
            resolve_data_dir(&system, &allowed, home).unwrap(),
            resolve(Path::new("/data/sc"))
        );
    }

    #[tokio::test]
    async fn validation_messages_match_upstream() {
        let home = Path::new("/home/me");
        let msg = |req: StreamDeckRequest| async move { create(&req, &[], home).await.unwrap_err().to_string() };
        let mut req = request(InstallType::Flatpak);
        req.button_count = 3;
        assert_eq!(msg(req.clone()).await, "The button count must be between 4 and 64.");
        req.button_count = 65;
        assert_eq!(msg(req.clone()).await, "The button count must be between 4 and 64.");
        req.button_count = 6;
        req.command_prefix = Some("a$b".into());
        assert_eq!(
            msg(req.clone()).await,
            "The command prefix must not contain \" ` $ or \\"
        );
        req.command_prefix = None;
        req.creator = "a/b".into();
        assert_eq!(msg(req.clone()).await, "Invalid creator.");
        req.creator = "Me".into();
        assert_eq!(
            msg(StreamDeckRequest {
                install_type: InstallType::System,
                ..req.clone()
            })
            .await,
            "Pick the output directory with the Browse button first."
        );
        req.realms = realms(&[("R", &["bad$.png"])]);
        assert_eq!(msg(req).await, "No maps found for the selected creator.");
    }

    #[tokio::test]
    async fn create_writes_pages_into_the_chosen_directory() {
        let dir = tempfile::tempdir().unwrap();
        let chosen = dir.path().join("sc");
        let mut req = request(InstallType::System);
        req.output_dir = Some(chosen.clone());
        req.command_prefix = Some(String::new());
        req.realms = realms(&[("R1", &["Map One.png"]), ("R2", &["A.png", "B.png", "C.png", "D.png"])]);

        let result = create(&req, std::slice::from_ref(&chosen), dir.path()).await.unwrap();
        assert_eq!(
            result,
            StreamDeckResult {
                pages: 4,
                dir: resolve(&chosen).join("pages")
            }
        );
        let main = std::fs::read_to_string(result.dir.join("DeadByDaylight.json")).unwrap();
        assert!(main.starts_with("{\n  \"keys\": {\n    \"0x0\""), "{main}");
        let r1: Value = serde_json::from_slice(&std::fs::read(result.dir.join("R1_page1.json")).unwrap()).unwrap();
        let command = r1["keys"]["0x0"]["states"]["0"]["actions"][0]["settings"]["command"]
            .as_str()
            .unwrap();
        assert_eq!(command, "\"dbd-map-tool\" show-map=\"Me/R1/Map One.png\"");
        let nav = r1["keys"]["2x1"]["states"]["0"]["media"]["path"].as_str().unwrap();
        assert!(
            Path::new(nav).ends_with(Path::new("icons").join("white").join("arrow-left.svg")),
            "{nav}"
        );
    }

    #[tokio::test]
    async fn flatpak_install_uses_the_flatpak_icon_theme() {
        let home = tempfile::tempdir().unwrap();
        let result = create(&request(InstallType::Flatpak), &[], home.path()).await.unwrap();
        assert_eq!(result.dir, flatpak_data_dir(home.path()).join("pages"));
        let page: Value = serde_json::from_slice(&std::fs::read(result.dir.join("R1_page1.json")).unwrap()).unwrap();
        let icon = page["keys"]["2x1"]["states"]["0"]["media"]["path"].as_str().unwrap();
        assert!(icon.contains("com_axolotlmaid_FontAwesomeIcons"), "{icon}");
    }

    #[tokio::test]
    async fn write_pages_refuses_files_outside_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let pages_dir = dir.path().join("pages");
        for bad in ["../evil.json", "sub/x.json", "..", "/abs.json", ""] {
            let err = write_pages(&pages_dir, &[(bad.to_owned(), json!({}))])
                .await
                .unwrap_err();
            assert!(matches!(err, StreamDeckError::UnsafeTarget(_)), "{bad:?}: {err}");
        }
        // Nothing is written when any entry is refused.
        let mixed = [
            ("ok.json".to_owned(), json!({})),
            ("../evil.json".to_owned(), json!({})),
        ];
        assert!(write_pages(&pages_dir, &mixed).await.is_err());
        assert!(!pages_dir.join("ok.json").exists());
        assert!(!dir.path().join("evil.json").exists());
    }

    #[test]
    fn request_deserialises_camel_case() {
        let req: StreamDeckRequest = serde_json::from_value(json!({
            "installType": "system", "outputDir": "/x", "buttonCount": 6,
            "commandPrefix": "p", "creator": "Me", "realms": { "B": ["b.png"], "A": ["a.png"] },
        }))
        .unwrap();
        assert_eq!(req.install_type, InstallType::System);
        assert_eq!(
            req.realms.keys().collect::<Vec<_>>(),
            ["B", "A"],
            "realm order is preserved"
        );
    }
}
