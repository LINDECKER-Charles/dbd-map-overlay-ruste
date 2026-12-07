//! Build script: Tauri codegen, the app command manifest that lets each
//! capability grant commands per window, and the C++ runtime shipped with the
//! Windows installer.

use std::path::{Path, PathBuf};

const COMMANDS: &[&str] = &[
    "overlay_ready",
    "overlay_report",
    "app_info",
    "get_displays",
    "startup_state",
    "open_external",
    "save_debug_log",
    "get_settings",
    "set_setting",
    "get_library",
    "sync_maps",
    "add_custom_map",
    "delete_custom_map",
    "player_state",
    "show_map",
    "toggle_map",
    "set_preview",
    "set_positioning",
    "set_gallery_creator",
    "open_obs",
    "detection_state",
    "set_detection_enabled",
    "lobby_state",
    "lobby_create",
    "lobby_join",
    "lobby_set_open",
    "lobby_leave",
    "lobby_refresh",
    "hotkeys_state",
    "save_map_hotkey",
    "delete_map_hotkey",
    "save_system_hotkey",
    "reset_system_hotkey",
    "suspend_hotkeys",
    "get_doc",
    "pick_directory",
    "create_streamdeck",
    "update_state",
    "install_update",
];

/// The Microsoft C++ runtime ONNX Runtime links against, staged into
/// `app/vcredist/` and installed next to the executable
/// (`tauri.windows.conf.json`). An older system copy than the toolset that
/// built ORT crashes in `std::mutex`, so the app never relies on it.
const VC_RUNTIME: &[&str] = &[
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // ONNX Runtime imports DirectML.dll although inference stays on the
        // CPU provider: delay-load it so a system without it still starts.
        println!("cargo:rustc-link-arg=/DELAYLOAD:DirectML.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
        if let Err(e) = stage_vc_runtime() {
            eprintln!("C++ runtime: {e}. Point DBD_VCREDIST_DIR at a Microsoft.VC14x.CRT folder.");
            std::process::exit(1);
        }
    }
    let attributes = tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    if let Err(e) = tauri_build::try_build(attributes) {
        eprintln!("tauri-build failed: {e:#}");
        std::process::exit(1);
    }
}

fn stage_vc_runtime() -> Result<(), String> {
    println!("cargo:rerun-if-env-changed=DBD_VCREDIST_DIR");
    println!("cargo:rerun-if-env-changed=VCToolsRedistDir");
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default().as_str() {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        other => return Err(format!("unsupported architecture {other:?}")),
    };
    let source = match std::env::var_os("DBD_VCREDIST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => find_crt(arch).ok_or("no Visual C++ redistributable found")?,
    };
    let staging =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR unset")?).join("vcredist");
    std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    for dll in VC_RUNTIME {
        let from = source.join(dll);
        let bytes = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
        let to = staging.join(dll);
        // Rewriting an unchanged file would rerun this script on every build.
        if std::fs::read(&to).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&to, &bytes).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    Ok(())
}

/// The newest `VC\Redist\MSVC\<version>\<arch>\Microsoft.VC*.CRT` folder:
/// the developer shell's, else any Visual Studio installation's.
fn find_crt(arch: &str) -> Option<PathBuf> {
    let mut versions: Vec<PathBuf> = std::env::var_os("VCToolsRedistDir")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    for install in vs_installations() {
        if let Ok(entries) = std::fs::read_dir(install.join("VC").join("Redist").join("MSVC")) {
            versions.extend(entries.flatten().map(|e| e.path()));
        }
    }
    versions
        .into_iter()
        .filter_map(|dir| Some((version_of(&dir)?, crt_in(&dir.join(arch))?)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, crt)| crt)
}

fn vs_installations() -> Vec<PathBuf> {
    let Some(program_files) = std::env::var_os("ProgramFiles(x86)") else {
        return Vec::new();
    };
    let vswhere = Path::new(&program_files)
        .join("Microsoft Visual Studio")
        .join("Installer")
        .join("vswhere.exe");
    std::process::Command::new(vswhere)
        .args(["-all", "-products", "*", "-property", "installationPath", "-utf8"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| PathBuf::from(l.trim()))
                .collect()
        })
        .unwrap_or_default()
}

fn version_of(dir: &Path) -> Option<Vec<u32>> {
    let name = dir.file_name()?.to_str()?;
    name.split('.').map(|part| part.parse().ok()).collect()
}

fn crt_in(arch_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(arch_dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.starts_with("Microsoft.VC") && Path::new(n).extension().is_some_and(|e| e.eq_ignore_ascii_case("crt"))
        }) && p.join(VC_RUNTIME[0]).is_file()
    })
}
