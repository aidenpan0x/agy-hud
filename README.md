# agy-hud

[![CI](https://github.com/aidenpan0x/agy-hud/actions/workflows/ci.yml/badge.svg)](https://github.com/aidenpan0x/agy-hud/actions/workflows/ci.yml)

A Rust status line for Google Antigravity CLI (`agy`). See the current model, Git branch, context usage and quota below the prompt. Optional rows show tools, agents, tasks and session costs when the session provides that data.

## Try it

With Git and a current stable Rust toolchain installed, build a local copy and preview the demo session.

```sh
git clone https://github.com/aidenpan0x/agy-hud.git
cd agy-hud
cargo build --release --locked
./target/release/agy-hud preview --width 100
./target/release/agy-hud preview --set language=zh-Hans --set lineLayout=compact
```

Preview leaves your settings and external usage snapshot untouched.

## Enable the status line

```sh
./target/release/agy-hud install
agy-hud doctor
```

The installer copies the binary into `~/.gemini/antigravity-cli/bin`, registers that copy in `~/.gemini/antigravity-cli/settings.json` and links it as `~/.local/bin/agy-hud`, next to `agy`, so `agy-hud` runs by name wherever `agy` does. It leaves alone an existing `~/.local/bin/agy-hud` that it did not create. After building a newer version, run its `install` again to update the copy. To keep the built-in status line visible too, use `agy-hud install --stack-with-default --padding 1`.

If another command owns the status line, installation stops. Use `agy-hud install --replace` to save the previous entry in `agy-hud.backup.json` and switch to agy-hud.

Run `agy-hud uninstall` to restore that entry or remove the agy-hud registration. It also removes the installed copy and its link. It leaves third-party commands and custom wrappers alone. Both `uninstall` and `doctor` take no arguments. Unsupported flags such as `uninstall --dry-run` return exit code 1 without changing settings.

## Customize

```sh
agy-hud schema usagePace
agy-hud set language=zh-Hans display.usagePace=true display.showTools=true
agy-hud preview --last
agy-hud set --undo
```

`preview --last` needs a saved session from a live render. Use plain `preview` before your first session. Choose English (`en`), Simplified Chinese (`zh-Hans`), Traditional Chinese (`zh-Hant`) or Brazilian Portuguese (`pt-BR`).

See the [minimal English configuration](examples/minimal-en.json) and [expanded Chinese configuration](examples/full-zh-hans.json). Global settings live in `~/.gemini/antigravity-cli/agy-hud.json`. Set `AGY_HUD_CONFIG_DIR` to change the configuration directory or `AGY_HUD_DATA_DIR` to relocate session data. Keep local snapshots private because they can contain session details.

## Full Chinese layout and cost estimates

The [full Chinese example](examples/full-zh-hans.json) displays absolute paths and the full account email. Hide these before screen sharing with `agy-hud set pathLevels=1 display.showAuthUser=false`. Expanded Git details show up to five changed files, the remaining file count and untracked files.

To enable cost estimates on an existing configuration, run

```sh
agy-hud set display.estimateCost=true display.showCost=true display.showDailyCost=true display.showWeeklyCost=true display.weeklyCostPeriod=monday
agy-hud set 'display.costRates=[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]'
```

With no native cost, the HUD prices transcript tokens with the rates in `display.costRates`. Each entry gives one model's USD price per million tokens for input, cached reads, output and cache creation. An entry also covers that model's reasoning-effort variants, so `gemini-4-carbon` prices `gemini-4-carbon-high`. The binary carries no prices, and `set` replaces the whole list, so include every model you use. The [full Chinese example](examples/full-zh-hans.json) lists [Google's standard global API prices](https://cloud.google.com/model-garden/pricing) as of December 19, 2026 for Gemini 4 Carbon, Argon, Neon and Hydrogen. Google lists no cache-write price for Carbon and Argon, so the example charges cache creation at their input price, and its Neon and Hydrogen cache-write prices take effect on January 12, 2027. This estimates equivalent token charges, excluding subscription fees, discounts and tool charges.

A tilde marks an estimate, including any daily or weekly total that contains one. A dash means the required data is missing or a model in the session has no configured rate. A native bill replaces the corresponding estimate. The ledger covers sessions observed by the HUD and groups dated usage by local day. Undated usage counts from first observation. Preview does not update the ledger. Quota percentages come from reported usage only.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Licensed under the [MIT License](LICENSE).
