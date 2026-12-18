# agy-hud

[![CI](https://github.com/aidenpan0x/agy-hud/actions/workflows/ci.yml/badge.svg)](https://github.com/aidenpan0x/agy-hud/actions/workflows/ci.yml)

A Rust status line for Google Antigravity CLI (`agy`). See the current model, Git branch, context usage and quota below the prompt. Optional rows show tools, agents, tasks and session costs when the session provides that data.

## Try it

With Git and a current stable Rust toolchain installed, build a local copy and preview the demo session.

```sh
git clone https://github.com/aidenpan0x/agy-hud.git
cd agy-hud
cargo install --path . --locked
agy-hud preview --width 100
agy-hud preview --set language=zh-Hans --set lineLayout=compact
```

Cargo normally puts the binary in `~/.cargo/bin`. Make sure that directory is on your `PATH`. Preview leaves your settings and external usage snapshot untouched.

## Enable the status line

```sh
agy-hud install
agy-hud doctor
```

The installer registers the binary in `~/.gemini/antigravity-cli/settings.json`. To keep the built-in status line visible too, use `agy-hud install --stack-with-default --padding 1`.

If another command owns the status line, installation stops. Use `agy-hud install --replace` to save the previous entry in `agy-hud.backup.json` and switch to agy-hud.

Run `agy-hud uninstall` to restore that entry or remove the agy-hud registration. It leaves third-party commands and custom wrappers alone. Both `uninstall` and `doctor` take no arguments. Unsupported flags such as `uninstall --dry-run` return exit code 1 without changing settings.

## Customize

```sh
agy-hud schema usagePace
agy-hud set language=zh-Hans display.usagePace=true display.showTools=true
agy-hud preview --last
agy-hud set --undo
```

`preview --last` needs a saved session from a live render. Use plain `preview` before your first session. Choose English (`en`), Simplified Chinese (`zh-Hans`), Traditional Chinese (`zh-Hant`) or Brazilian Portuguese (`pt-BR`).

See the [minimal English configuration](examples/minimal-en.json) and [expanded Chinese configuration](examples/full-zh-hans.json). Global settings live in `~/.gemini/antigravity-cli/agy-hud.json`. Set `AGY_HUD_CONFIG_DIR` to change the configuration directory or `AGY_HUD_DATA_DIR` to relocate session data. Keep local snapshots private because they can contain session details.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Licensed under the [MIT License](LICENSE).
