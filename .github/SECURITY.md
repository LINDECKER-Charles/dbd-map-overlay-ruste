# Security

[![security](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/security.yml/badge.svg)](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/actions/workflows/security.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/LINDECKER-Charles/dbd-map-overlay-ruste/badge)](https://scorecard.dev/viewer/?uri=github.com/LINDECKER-Charles/dbd-map-overlay-ruste)

## Supported versions

| Version | Supported |
|---|---|
| Latest [release](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/releases/latest) | ✅ Security fixes, shipped as a new release and delivered by the built-in updater |
| Any older release | ❌ Update to the latest release |

While the project is in `0.x`, fixes land on the latest release only.

## Reporting a vulnerability

Report it privately through GitHub's
[private vulnerability reporting](https://github.com/LINDECKER-Charles/dbd-map-overlay-ruste/security/advisories/new)
(*Security* tab → *Report a vulnerability*). Only the maintainer sees the report.

**Please do not open a public issue, pull request or discussion** for a
vulnerability, and do not publish a reproducer before a fix is released.

Include what you can of:

- the affected version (shown in the app's side navigation, or in the installer's file name) and the Windows version;
- the impact: what an attacker gains, and what they need to control first
  (a lobby member, a network position, a file on disk…);
- steps or a proof of concept that reproduce it;
- a suggested fix, if you have one.

## What happens next

The project has a single maintainer, so these are best-effort aims, not
contractual commitments:

| Step | Aim |
|---|---|
| Acknowledge the report | within 7 days |
| Assess it: confirmed or not, severity, affected versions | within 14 days |
| Release a fix for a high or critical issue | within 30 days of the assessment |

Disclosure is coordinated: the GitHub security advisory is published together
with the fixed release (with a CVE when one is warranted), and you are credited
unless you prefer not to be.

## Scope

In scope:

- the application as released here: the installer, the app, its updater;
- the boundary between the interface (WebView) and the backend: IPC commands,
  per-window capabilities, the `dbdimg` image scheme;
- how the app handles what it receives from the network: lobby data, remote
  documentation, the map catalogue and its images, OCR models;
- the files it writes under your profile;
- the build and release pipeline of this repository (`.github/workflows/`).

Out of scope:

- the services the app talks to but does not run — the shared-lobby server and
  the map catalogue of [DBD Map Overlay](https://github.com/LucaFontanot/dbd-map-overlay),
  PaddleOCR's model hosts: report those to their owners;
- Dead by Daylight itself and its anti-cheat;
- attacks that need write access to your user profile: an attacker with that
  access already runs code as you;
- SmartScreen's warning on the installer (see *Release integrity* below);
- social engineering.

## Threat model

The app reads the game's window, shows an overlay on top of it, and talks to a
handful of remote services. The risks, in the order they matter:

### 1. Untrusted data from the network

- **Lobby.** Other members' choices are map *keys*, resolved against the local
  catalogue and never used as file paths. Custom map images they share are
  decoded and validated before use. The lobby token never leaves the backend:
  it is hidden from `Debug` output and logs, and absent from the debug journal
  (settings are exported through an allowlist).
- **Remote documentation** (FAQ, changelog, credits) is Markdown rendered to
  HTML and sanitised with `ammonia` before it reaches the WebView.
- **Map catalogue.** Synchronised files go through `safe_join` (no `..`, no
  drive prefix, no NUL), are written to a `.part` file then renamed, and a
  catalogue that comes back empty or partial never deletes local maps.
- **OCR models** are downloaded over HTTPS and checked for completeness (size),
  not against a pinned digest: their integrity rests on TLS and the hosts.

### 2. The WebView

- Strict CSP: no remote script; images limited to `dbdimg` and the GitHub hosts
  of the documentation; local fonts only. `freezePrototype` is on.
- Capabilities per window: the main window has the application commands; the
  overlay and OBS pages can call only `overlay_ready` and `overlay_report`.
- `open_external` accepts http(s) URLs only; Stream Deck page values containing
  shell metacharacters are refused.
- `dbdimg` refuses internal files (`.md5cache.json*`, `*.part`) and derives the
  MIME type from the bytes, not from the name.

### 3. Local files

Settings are written atomically (temporary file, then rename); a corrupt file
is moved aside as `.bak`, never silently overwritten.

### 4. Memory safety

`unsafe_code` is denied workspace-wide, except the Win32 FFI confined to
`app/src/win32.rs`. ONNX Runtime (C++) is linked statically from the prebuilt
binaries of [`ort`](https://ort.pyke.io/), downloaded at build time.

### 5. Release integrity

- **Builds.** Installers are built by GitHub Actions from the tagged commit,
  from a clean state (no build cache), in a job that is the only one able to
  read the signing key (a `release` environment restricted to `main`).
- **Updates.** Every update is signed with the project's minisign key; the app
  embeds the public key and refuses an update whose signature does not match.
- **Provenance.** Each installer carries a SLSA build-provenance attestation,
  also attached to the release as `<installer>.intoto.jsonl`:

  ```sh
  gh attestation verify dbd-map-overlay_<version>_x64-setup.exe --repo LINDECKER-Charles/dbd-map-overlay-ruste
  ```

- **Authenticode.** The installer is not code-signed with a Windows
  certificate yet, so SmartScreen warns on first launch. Check the attestation
  or the `SHA256SUMS.txt` of the release before running it.

## Automated checks

| Check | Where | What |
|---|---|---|
| CodeQL | `security.yml` | `rust`, `actions`, `javascript-typescript` — `security-extended` + `security-and-quality` |
| cargo-deny | `security.yml` | RustSec advisories, licences, banned and unknown sources (`deny.toml`) |
| gitleaks | `security.yml` | secrets in the whole history (`.gitleaks.toml`) |
| zizmor | `security.yml` | workflow security: injection, permissions, credentials, pinning |
| OSV-Scanner (through Scorecard) | `scorecard.yml` | known advisories in `Cargo.lock`; justified exceptions in `osv-scanner.toml` |
| ClusterFuzzLite | `fuzz.yml` | libFuzzer + AddressSanitizer on the parsers of untrusted input (`fuzz/`): image-protocol paths, lobby server answers, remote markdown |
| OpenSSF Scorecard | `scorecard.yml` | supply-chain posture, published behind the badge above |
| Clippy (pedantic, `-D warnings`) + tests | `ci.yml` | every pull request and push to `main` |
| Dependabot | `dependabot.yml` | weekly grouped updates (Cargo, toolchain, Actions) behind a cooldown; security updates immediately |
| Secret scanning + push protection | repository settings | GitHub-side |

Every action is pinned by commit SHA, every workflow starts with read-only
permissions and raises them per job, and no checkout keeps its credentials.

Run the same checks locally:

```sh
cargo fmt --all --check
cargo clippy --workspace --exclude dbd-ui --all-targets --locked -- -D warnings
cargo clippy -p dbd-ui --target wasm32-unknown-unknown --all-targets --locked -- -D warnings
cargo test --workspace --exclude dbd-ui --locked
cargo deny check
```
