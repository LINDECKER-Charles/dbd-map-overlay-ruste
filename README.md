<div align="center">

# DBD Map Overlay — Rust port

**The current Dead by Daylight map, with its callouts, on top of the game.**
Detected automatically from the loading screen, or picked by hand.

[![Latest release](https://img.shields.io/github/v/release/LINDECKER-Charles/dbd-map-overlay-ruste?sort=semver)](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/releases/latest)
[![ci](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/ci.yml/badge.svg)](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/ci.yml)
[![security](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/security.yml/badge.svg)](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/security.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/LINDECKER-Charles/dbd-map-overlay-ruste/badge)](https://scorecard.dev/viewer/?uri=github.com/LINDECKER-Charles/dbd-map-overlay-ruste)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20x64-0078D4)](#install)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

</div>

---

A rewrite in Rust — [Tauri 2](https://tauri.app/) shell, [Leptos](https://leptos.dev/)
interface, native detection and OCR — of
[DBD Map Overlay](https://github.com/LucaFontanot/dbd-map-overlay) by Luca Fontanot.
It keeps the original's map catalogue, its shared-lobby protocol and the
format of its settings and hotkey files.

> Unofficial tool, not affiliated with or endorsed by Behaviour Interactive.
> It only reads the game window, like a screen recorder: it never touches the
> game's memory or files.

## Features

- **Automatic detection.** OCR (PaddleOCR PP-OCRv5) reads the map name on the
  loading screen (14 languages), shows the map as the match starts and hides
  it when the match ends. Or press **F8** to read it on demand.
- **Overlay** that stays on top of the game without taking the focus or the
  clicks: any corner of any monitor, size, opacity, rotation.
- **Map gallery** with fuzzy search, grouped by realm, filtered by creator;
  **custom maps** imported from your own images.
- **Shared lobby**: friends in the same lobby see the map one of you picks.
- **Hotkeys**, global, per action and per map: lobby (`Ctrl+P`), show/hide
  (`Ctrl+H`), rotate the map 90° (`Ctrl+R`), detection (`F8`).
- **OBS window** (green background) for streamers, and **Stream Deck** pages
  (StreamController).
- Runs from the notification area; hotkeys, lobby and detection keep working
  with the window closed.
- **Signed automatic updates** from this repository's releases.

What differs from the original app, and why: [docs/parite.md](docs/parite.md) (French).

## Install

1. Download `dbd-map-overlay_<version>_x64-setup.exe` from the
   [latest release](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/releases/latest).
2. Run it. It installs for the current user only (no administrator rights) and
   fetches Microsoft WebView2 if Windows lacks it.

Requirements: Windows 10 or 11, x64.

The installer is not signed with a Windows code-signing certificate yet, so
SmartScreen may warn on first launch (*More info → Run anyway*). Every
installer is built by GitHub Actions and carries a build-provenance
attestation you can check before running it:

```sh
gh attestation verify dbd-map-overlay_<version>_x64-setup.exe --repo LINDECKER-Charles/dbd-map-overlay-ruste
```

The same provenance is attached to the release as
`dbd-map-overlay_<version>_x64-setup.exe.intoto.jsonl`, for an offline check
(`--bundle <that file>`).

Updates download in the background and install when the app closes (or right
away, from the notice in the app). They are signed: the app refuses an update
that was not signed with this project's key.

## Network access

The app connects to:

| Host | Why |
|---|---|
| `raw.githubusercontent.com` (LucaFontanot/dbd-map-overlay) | Map catalogue and images, in-app FAQ and credits |
| `dbdmap.lucaservers.com` | Shared lobby, only while you are in one |
| `huggingface.co`, `paddle-model-ecology.bj.bcebos.com` | OCR models, downloaded once per language |
| `github.com` (this repository's releases) | Update check at startup |

No telemetry, no account. The lobby token stays on your machine.

## Build from source

See [CONTRIBUTING.md](.github/CONTRIBUTING.md#local-setup): Visual Studio C++
build tools, rustup (the toolchain is pinned in `rust-toolchain.toml`), `trunk`
and `tauri-cli`, then `cargo tauri build`. The architecture is described in
[docs/architecture.md](docs/architecture.md) (French).

## Contributing, security, support

- [Contributing](.github/CONTRIBUTING.md) — setup, checks, conventions, releases
- [Security policy](.github/SECURITY.md) — report a vulnerability privately; threat model
- [Support](.github/SUPPORT.md) — where to ask, what to include
- [Code of conduct](.github/CODE_OF_CONDUCT.md)
- [Changelog](CHANGELOG.md)

## Credits and licence

Licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE).

- **[DBD Map Overlay](https://github.com/LucaFontanot/dbd-map-overlay)** by Luca
  Fontanot (Apache-2.0): the original application, its map catalogue and the
  shared-lobby service.
- **Map images and callouts**: their respective creators, credited in the app
  (*Credits*).
- **OCR**: [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) PP-OCRv5
  models (Apache-2.0) on [ONNX Runtime](https://onnxruntime.ai/) via
  [`ort`](https://ort.pyke.io/).
- **Fonts**: Roboto and Roboto Condensed (Apache-2.0).

Dead by Daylight and its visuals are trademarks and property of Behaviour
Interactive Inc.
