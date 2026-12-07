# Contributing

Thanks for your interest in DBD Map Overlay. This guide covers the local setup,
the checks a pull request must pass, and the conventions of the repository.

- Questions and help: [SUPPORT.md](SUPPORT.md).
- Vulnerabilities: privately, see [SECURITY.md](SECURITY.md) — never in an issue.
- Behaviour: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Ways to contribute

- **Report a bug** with the [bug report form](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/issues/new?template=bug_report.yml).
- **Report a map that is not detected** with the [detection form](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/issues/new?template=map_detection.yml):
  a screenshot of the loading screen is the most useful thing you can send.
- **Propose a change** with the [feature request form](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/issues/new?template=feature_request.yml)
  before writing a large pull request, so the design can be agreed first.
- **Map images and callouts** come from the catalogue of the original project,
  [DBD Map Overlay](https://github.com/LucaFontanot/dbd-map-overlay): contribute
  them there.

## Architecture in one minute

A Cargo workspace (Rust edition 2024):

| Path | Role |
|---|---|
| `crates/core` | Pure domain shared with the interface: map catalogue and matching, settings, overlay geometry, the IPC contract (`ipc.rs`). Builds for wasm32. |
| `crates/detector` | Map detection: screen heuristics, OCR line matching, the detection state machine. No I/O. |
| `crates/ocr` | PaddleOCR (PP-OCRv5) on ONNX Runtime, model downloads. |
| `crates/capture` | Capture of the game window. |
| `crates/services` | Network and file services without Tauri: lobby, map sync, remote docs, Stream Deck pages. |
| `app` | The Tauri 2 shell: windows, commands, long-running services. |
| `ui` | The Leptos interface (wasm32, built by trunk) and the overlay/OBS pages. |

The backend owns the state; the interface reads snapshots and sends intents.
Details: [docs/architecture.md](../docs/architecture.md) (French), and
[docs/parite.md](../docs/parite.md) for the differences with the original app.

## Local setup

Windows 10/11 x64 is the supported platform.

1. [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
   with the *Desktop development with C++* workload (MSVC and the C++
   redistributable, which `app/build.rs` ships next to the executable).
2. [rustup](https://rustup.rs/). The toolchain, its components and the wasm32
   target are pinned in `rust-toolchain.toml` and installed on first use.
3. The build tools of the interface and the shell:

   ```sh
   cargo install trunk --locked
   cargo install tauri-cli --locked
   ```

Then:

| Command | What |
|---|---|
| `cargo tauri dev` | The app with hot reload of the interface |
| `trunk serve` (in `ui/`) | The interface alone in a browser, on a simulated backend — scenarios with `#/maps?mock=…` (see `ui/src/mock/mod.rs`) |
| `cargo tauri build` | The NSIS installer, in `target/release/bundle/nsis/` |

### Detection tests on real captures

The end-to-end detection tests read the captures of the original project and
the OCR models; they are skipped when either is missing. CI runs them. Locally:

```sh
git clone https://github.com/LucaFontanot/dbd-map-overlay ../dbd-map-overlay-upstream
cargo run --release -p dbd-ocr --example ocr_test -- \
  ../dbd-map-overlay-upstream/test/fixtures/map-detector/map-name-crop-forgotten-ruins.png --lang=all
```

`DBD_FIXTURES_DIR` and `DBD_OCR_MODELS_DIR` point elsewhere if needed.

## Checks before a pull request

CI runs exactly these, and a pull request is merged only when they pass:

```sh
cargo fmt --all --check
cargo clippy --workspace --exclude dbd-ui --all-targets --locked -- -D warnings
cargo clippy -p dbd-ui --target wasm32-unknown-unknown --all-targets --locked -- -D warnings
cargo test --workspace --exclude dbd-ui --locked
cargo deny check   # cargo install cargo-deny --locked
```

`dbd-ui` only builds for wasm32, hence its separate Clippy run.

### Fuzzing

`fuzz/` holds the [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz)
targets, in their own workspace; ClusterFuzzLite runs them on pull requests
that touch `crates/core` or `crates/services`, and weekly. Locally (nightly,
Linux or WSL):

```sh
cargo +nightly fuzz list
cargo +nightly fuzz run lobby_response -- -max_total_time=60
```

A new parser of untrusted input (network, protocol handler, file picked by the
user) gets a target there.

## Code conventions

- **Lints.** Clippy `pedantic` is on for the whole workspace and warnings are
  errors in CI. Allow a lint locally with a reason only when the code is
  clearer for it.
- **No `unsafe`** outside `app/src/win32.rs`.
- **Layering.** `dbd-detector` stays free of I/O (frames and OCR come through
  its ports); `dbd-services` knows nothing of Tauri; anything the interface and
  the backend exchange lives in `crates/core/src/ipc.rs`.
- **Interface text** goes through `ui/src/i18n/` in English and French; the
  backend sends codes, never user-facing text.
- **Tests** check behaviour, not implementation; a bug fix comes with the test
  that would have caught it.
- **Comments** explain *why*, not *what*.

## Branches, commits and pull requests

- Branch from `main`, named `type/short-description` (`fix/lobby-timeout`,
  `feat/map-preview`), one subject per branch.
- Commits and pull request titles follow [Conventional Commits](https://www.conventionalcommits.org/):
  `type(scope): description`, subject ≤ 72 characters. The project writes them
  in French; the maintainer rewords the squash commit if needed, so English is
  fine in a pull request.
- Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`,
  `chore`, `style`, `revert`. A breaking change is flagged with a
  `BREAKING CHANGE:` footer.
- Scopes follow the path: `core`, `detector`, `ocr`, `capture`, `services`,
  `app`, `ui`, `ci` (`.github/`), `docs`; root configuration takes none.

The type matters: `feat` and `fix` drive the version and the release notes
(see below).

## Releases

Releases are automated with [release-please](https://github.com/googleapis/release-please):

1. Each push to `main` updates a *release pull request* that bumps the version
   (`Cargo.toml`, `Cargo.lock`) and the [changelog](../CHANGELOG.md) from the
   Conventional Commits since the last release.
2. Merging it tags the commit; the release workflow builds the installer,
   signs it for the updater, attests its provenance, attaches it to the GitHub
   release and publishes it.
3. Installed apps pick the new version up through their updater.

## Licence

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](../LICENSE), like the rest of the project.
