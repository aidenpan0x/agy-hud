---
name: hud
description: Install, configure, preview, and diagnose the agy-hud real-time status line for Google Antigravity CLI (agy). Activate when the user wants to enable agy-hud, switch HUD language (en/zh-Hans/zh-Hant/pt-BR), customize layout or colors, inspect quota pace, or troubleshoot statusLine rendering.
---

# AGY HUD Management Skill

Use this skill to set up, customize, preview, or troubleshoot the `agy-hud` status line binary for Google Antigravity CLI (`agy`).

## 1. Locate or Build the Binary

1. Check whether `agy-hud` is already on `PATH` (`agy-hud --version`).
2. If running from a source checkout without a prebuilt binary, compile the release binary first:
   ```bash
   cargo build --release
   ```
   Then invoke `./target/release/agy-hud` for installation.

## 2. Install or Uninstall in Antigravity CLI

- **Standard install** (copies the binary into `~/.gemini/antigravity-cli/bin`, writes the `statusLine` object into `~/.gemini/antigravity-cli/settings.json` and links `~/.local/bin/agy-hud` so the command runs by name):
  ```bash
  agy-hud install
  ```
- **Stack below default Antigravity status line with 1-line top padding**:
  ```bash
  agy-hud install --stack-with-default --padding 1
  ```
- **Back up an existing custom `statusLine` and migrate local `claude-hud` settings**:
  ```bash
  agy-hud install --replace --migrate-claude-hud
  ```
- **Uninstall, restore the previous `statusLine` backup and remove the installed binary and its link**:
  ```bash
  agy-hud uninstall
  ```

## 3. Configure Language, Layout & Elements

Configuration keys are validated before saving, and an undo snapshot is recorded automatically.

- **Search available keys and defaults**:
  ```bash
  agy-hud schema
  agy-hud schema usagePace
  agy-hud schema language
  ```
- **Apply validated settings** (e.g. Simplified Chinese + quota pace alerts + tools/todos tracking):
  ```bash
  agy-hud set language=zh-Hans display.usagePace=true display.showTools=true display.showTodos=true
  ```
- **Switch between `expanded` and `compact` layouts**:
  ```bash
  agy-hud set lineLayout=compact showSeparators=true
  ```
- **Revert the last `set` change**:
  ```bash
  agy-hud set --undo
  ```

## 4. Preview & Diagnose

- **Sandbox preview without modifying disk config**:
  ```bash
  agy-hud preview --set language=zh-Hans --width 100
  ```
- **Replay the most recent live `agy` session render**:
  ```bash
  agy-hud preview --last
  ```
- **Run health & configuration diagnostics** (outputs structured JSON with automatic secret redaction):
  ```bash
  agy-hud doctor
  ```
- **Generate a privacy-masked bug report** (equiwidth masking for paths, branches, emails, and CJK titles):
  ```bash
  agy-hud report --note "Describe issue" --expect "Expected layout behavior"
  ```
