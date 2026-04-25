# codex-linux-desktop

A Rust-based build tool that repackages the Codex macOS DMG application into a distributable Linux Electron RPM package.

## Overview

This tool automates the cross-platform repackaging workflow:
1. Downloads the Codex macOS DMG
2. Extracts the `.app` bundle
3. Stages an Electron Linux runtime
4. Patches the application for Linux compatibility
5. Rebuilds native modules (better-sqlite3, node-pty) for Linux
6. Produces a distributable RPM package

## Architecture

The codebase is organized into focused modules (~2,100 lines total):

| Module | Lines | Responsibility |
|--------|-------|----------------|
| `src/main.rs` | ~1,100 | Entry point, CLI parsing, pipeline orchestration |
| `src/config.rs` | ~150 | Configuration data structures and defaults |
| `src/patch.rs` | ~180 | Linux UI/runtime patch functions |
| `src/rpm.rs` | ~240 | RPM package building |
| `src/utils.rs` | ~430 | Shared utilities (file ops, ASAR handling, command execution) |

## Tech Stack

| Component | Technology |
|-----------|------------|
| Language | Rust (2024 edition) |
| CLI | clap v4.5 |
| HTTP Client | reqwest (blocking, rustls) |
| Archive Handling | asar v0.3, 7z |
| Package Build | rpmbuild |
| Native Module Rebuild | npm + @electron/rebuild |

## Configuration

Configuration is defined via `PipelineConfig` in `src/config.rs`:

```toml
[app]
display_name = "Codex"
package_name = "codex-desktop"
binary_name = "codex-desktop"
desktop_categories = ["Development"]
startup_wm_class = "codex-desktop"
url_schemes = ["codex"]

[electron]
version_override = "41.2.0"
download_url = "https://..."

[replacements]
codex_bin = "/path/to/codex"
chronicle_bin = "/path/to/chronicle"
pty_node = "/path/to/pty.node"
better_sqlite3_node = "/path/to/better_sqlite3.node"

[patch]
strip_macos_resources = true
remove_globs = ["resources/native/sparkle.node", "resources/*.lproj"]
text_replacements = []

[rpm]
release = "1"
install_prefix = "/opt/codex-desktop"
icon_png = "/path/to/icon.png"
```

## Dependencies

### Rust Crates

| Crate | Version | Purpose |
|-------|---------|---------|
| anyhow | 1.0 | Error handling |
| asar | 0.3 | ASAR archive handling |
| clap | 4.5 | CLI argument parsing |
| globset | 0.4 | Glob pattern matching |
| plist | 1.8 | Property list parsing |
| regex | 1.11 | Regex operations |
| reqwest | 0.13 | HTTP client |
| serde / serde_json | 1.0 | Serialization |
| toml | 1.1.2 | TOML config parsing |
| walkdir | 2.5 | Directory traversal |

### External Tools

| Tool | Purpose |
|------|---------|
| 7z | DMG extraction |
| npm / npx | Node.js package management |
| rpmbuild | RPM package creation |
| @electron/rebuild | Native module recompilation |

## Patches

The tool applies the following patches to achieve Linux compatibility. All patches are applied via `src/patch.rs`.

### UI & Window Patches

| Patch | Target | Description |
|-------|--------|-------------|
| `autoHideMenuBar` | Window options | Extends `autoHideMenuBar:!0` to Linux (was Win32 only) |
| `icon` | Window options | Sets window icon via `D.setIcon(process.resourcesPath+...)` |
| `setMenuBarVisibility` | Menu bar | Hides menu bar on Linux via `D.setMenuBarVisibility(!1)` |
| `setIcon` timing | Window events | Injects icon set before `ready-to-show` event |
| `background` | Colors | Replaces transparent Mica background with dark/light based on `prefersDarkColors` |
| `opaqueWindows` | Window defaults | Sets `opaqueWindows` to `true` on Linux for consistent rendering |

### System Integration Patches

| Patch | Target | Description |
|-------|--------|-------------|
| `fileManager` | File manager config | Adds Linux entry with `shell.openPath` for file operations |
| `quitDialog` | Quit dialog | Simplifies Linux quit dialog title to avoid duplicates |
| `tray` | Tray creation | Enables system tray on Linux (removes `!=linux` check) |
| `trayMenu` | Tray menu | Replaces default menu with Linux-specific options |

**Linux Tray Menu Options:**
- Copy app info (name + version to clipboard)
- Reload focused window
- Open main window
- Open companion window
- Quit

### macOS Resource Stripping

Removes macOS-specific resources from the packaged app:

| Pattern | Files Removed |
|---------|---------------|
| `resources/native/sparkle.node` | Sparkle auto-updater |
| `resources/native/launch-services-helper` | Launch services |
| `resources/electron.icns` | macOS app icon |
| `resources/Assets.car` | macOS asset catalog |
| `resources/*.lproj` | Localization folders |

### User-Defined Text Replacements

Custom patches can be configured via TOML:

```toml
[[patch.text_replacements]]
path_glob = "**/*.js"
find = "old_string"
replace_with = "new_string"
```

Each replacement optionally filters by `path_glob` pattern.

## Building

```bash
cargo build --release
```

## Usage

```bash
cargo run --release -- [OPTIONS]
```

### Options

- `--dmg <PATH>` - Path to local Codex DMG (default: download from remote URL)
- `--config <FILE>` - TOML configuration file
- `--output <DIR>` - Output directory for RPM package
- `--work <DIR>` - Working directory for build artifacts

## Output

The build produces an RPM package containing:
- `/opt/codex-desktop/` - Application files (executable, resources, ASAR archive)
- `/usr/bin/codex-desktop` - Launcher symlink
- Desktop entry and icon at standard locations

## Runtime Dependencies

The packaged RPM requires:
- **Codex CLI** (`@openai/codex` npm package) - must be in PATH
- **Python3** - for optional webview server on port 5175

The launcher script (`start.sh`) searches for `codex` in:
- `$CODEX_CLI_PATH` environment variable
- `$HOME/.local/bin/codex`
- `$HOME/.npm-global/bin/codex`
- `/usr/local/bin/codex`
- `/usr/bin/codex`

Install Codex CLI via: `npm i -g @openai/codex`

## Pipeline State

The pipeline state is persisted to `pipeline-state.json` for resumability. This allows interrupted builds to continue from where they left off.