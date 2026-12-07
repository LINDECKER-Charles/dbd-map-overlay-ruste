## What and why
<!-- One paragraph. Link the issue: "Closes #123". One subject per pull request. -->

## Checklist
- [ ] Title follows Conventional Commits (`type(scope): description`) — see CONTRIBUTING.md
- [ ] `cargo fmt --all --check`, both Clippy runs (native and wasm32) and
      `cargo test --workspace --exclude dbd-ui` pass locally
- [ ] Tests ship with the change and check behaviour, not implementation
- [ ] Interface text exists in English and French (`ui/src/i18n/`)
- [ ] IPC changes go through `crates/core/src/ipc.rs`; a new command is added to
      `app/build.rs` and granted to the right window only (`app/capabilities/`)
- [ ] Docs updated where behaviour changed (README, `docs/`)

## Tested by hand
<!-- What you ran for real: game language, resolution and display mode, overlay position, lobby… -->

## Screenshots
<!-- Interface or overlay change: before / after. -->
