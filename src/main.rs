mod config;
mod patch;
mod rpm;
mod utils;

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use config::{DmgInspection, PipelineConfig, PipelineState, TextReplacement};
use globset::{Glob, GlobSet, GlobSetBuilder};
use plist::Value as PlistValue;
use regex::Regex;
use reqwest::blocking::Client;

use serde_json::Value as JsonValue;
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, copy},
    path::{Path, PathBuf},
    time::Duration,
};
use walkdir::WalkDir;

const STATE_FILE: &str = "pipeline-state.json";
const APP_ASAR_WORK_DIR: &str = "app.asar.work";
const DMG_EXTRACT_DIR: &str = "dmg";
const DOWNLOADS_DIR: &str = "downloads";
const LINUX_APP_DIR: &str = "linux-app";
const LINUX_RUNTIME_DIR: &str = "linux-runtime";
const NATIVE_BUILD_DIR: &str = "native-build";
const DEFAULT_DMG_URL: &str = "https://persistent.oaistatic.com/codex-app-prod/Codex.dmg";

const ICON_256: &[u8] =
    include_bytes!("icons/icnsFile_ab5748f143a923ef2d12f65d8cfc8c5d_Codex_256x256x32.png");
const ICON_512: &[u8] =
    include_bytes!("icons/icnsFile_ab5748f143a923ef2d12f65d8cfc8c5d_Codex_512x512x32.png");
#[allow(dead_code)]
const ICON_1024: &[u8] =
    include_bytes!("icons/icnsFile_ab5748f143a923ef2d12f65d8cfc8c5d_Codex_1024x1024x32.png");

#[derive(Parser, Debug)]
#[command(name = "codex-linux-desktop")]
#[command(about = "Convert the Codex macOS DMG into a Linux Electron RPM")]
#[command(
    after_help = "Defaults:\n  --dmg: freshly download from https://persistent.oaistatic.com/codex-app-prod/Codex.dmg on each run\n  --config: built-in defaults\n  --outdir: ./dist\n  --workdir: ./dist/.work"
)]
struct Cli {
    #[arg(
        long,
        help = "Path to a local Codex.dmg [default: freshly download the upstream DMG on each run]"
    )]
    dmg: Option<PathBuf>,
    #[arg(long, help = "Path to a TOML config file [default: built-in defaults]")]
    config: Option<PathBuf>,
    #[arg(
        long,
        default_value = "./dist",
        help = "Directory for packaged artifacts"
    )]
    outdir: PathBuf,
    #[arg(
        long,
        default_value = "./dist/.work",
        help = "Working directory for extraction and patching"
    )]
    workdir: PathBuf,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let outdir = cli.outdir;
    let workdir = cli.workdir;
    utils::info(format!("output directory: {}", outdir.display()));
    utils::info(format!("work directory: {}", workdir.display()));
    let config = load_config_or_default(cli.config.as_deref())?;
    let dmg = obtain_dmg_path(&workdir, cli.dmg.as_deref())?;

    utils::info(format!("using DMG: {}", dmg.display()));
    let mut state = extract_dmg(&dmg, &workdir)?;
    stage_linux_runtime(&mut state, &config)?;
    patch_linux_app(&mut state, &config)?;
    let rpm_path = rpm::build_rpm_package(&mut state, &config, &outdir)?;
    state.save()?;
    utils::info(format!("rpm written to {}", rpm_path.display()));
    println!("{}", rpm_path.display());
    Ok(())
}

impl PipelineState {
    fn path_for(workdir: &Path) -> PathBuf {
        workdir.join(STATE_FILE)
    }

    fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.workdir)?;
        fs::write(
            Self::path_for(&self.workdir),
            serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }
}

fn load_config(path: &Path) -> Result<PipelineConfig> {
    let mut config: PipelineConfig = toml::from_str(
        &fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("failed to parse {}", path.display()))?;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    resolve_config_paths(&mut config, base);
    Ok(config)
}

fn load_config_or_default(path: Option<&Path>) -> Result<PipelineConfig> {
    match path {
        Some(path) => {
            utils::info(format!("loading config from {}", path.display()));
            load_config(path)
        }
        None => {
            utils::info("using built-in config defaults");
            Ok(PipelineConfig::default())
        }
    }
}

fn obtain_dmg_path(workdir: &Path, provided: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = provided {
        if !path.exists() {
            bail!("configured DMG {} does not exist", path.display());
        }
        utils::info(format!("using provided DMG {}", path.display()));
        return Ok(path.to_path_buf());
    }

    let download_dir = workdir.join(DOWNLOADS_DIR);
    fs::create_dir_all(&download_dir)?;
    let dmg_path = download_dir.join("Codex.dmg");
    let temp_path = download_dir.join("Codex.dmg.part");

    utils::info(format!(
        "downloading fresh DMG from {DEFAULT_DMG_URL} to {}",
        dmg_path.display()
    ));
    download_to_path(DEFAULT_DMG_URL, &temp_path, &dmg_path)?;
    utils::info(format!("downloaded DMG to {}", dmg_path.display()));
    Ok(dmg_path)
}

fn resolve_config_paths(config: &mut PipelineConfig, base: &Path) {
    resolve_optional_path(&mut config.electron.archive, base);
    resolve_optional_path(&mut config.replacements.codex_bin, base);
    resolve_optional_path(&mut config.replacements.chronicle_bin, base);
    resolve_optional_path(&mut config.replacements.node_bin, base);
    resolve_optional_path(&mut config.replacements.node_repl_bin, base);
    resolve_optional_path(&mut config.replacements.rg_bin, base);
    resolve_optional_path(&mut config.replacements.pty_node, base);
    resolve_optional_path(&mut config.replacements.better_sqlite3_node, base);
    resolve_optional_path(&mut config.rpm.icon_png, base);
    for value in config.replacements.extra_files.values_mut() {
        if value.is_relative() {
            *value = base.join(&*value);
        }
    }
}

fn resolve_optional_path(path: &mut Option<PathBuf>, base: &Path) {
    if let Some(current) = path.as_mut()
        && current.is_relative()
    {
        *current = base.join(&*current);
    }
}

fn download_to_path(url: &str, temp_path: &Path, final_path: &Path) -> Result<()> {
    if temp_path.exists() {
        fs::remove_file(temp_path)?;
    }

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(7_200))
        .build()?;
    let mut response = client
        .get(url)
        .send()
        .with_context(|| format!("failed to download from {url}"))?
        .error_for_status()
        .with_context(|| format!("download returned an error for {url}"))?;

    let mut file = fs::File::create(temp_path)?;
    let written = copy(&mut response, &mut file)?;
    if written == 0 {
        bail!("downloaded file from {url} was empty");
    }

    if final_path.exists() {
        fs::remove_file(final_path)?;
    }
    fs::rename(temp_path, final_path)?;
    Ok(())
}

fn inspect_dmg(dmg: &Path) -> Result<DmgInspection> {
    utils::info(format!("inspecting {}", dmg.display()));
    let listing = utils::run_command_capture("7z", ["l", "-ba"], dmg)?;
    let archive_paths = utils::parse_7z_listing(&listing)?;
    let app_plist = archive_paths
        .iter()
        .find(|path| path.ends_with(".app/Contents/Info.plist"))
        .cloned()
        .context("could not find .app bundle inside DMG")?;
    let archive_app_path = app_plist
        .strip_suffix("/Contents/Info.plist")
        .context("unexpected app bundle path")?
        .to_string();

    let plist_bytes = utils::run_command_capture_bytes("7z", ["x", "-so"], dmg, Some(&app_plist))?;
    let plist = PlistValue::from_reader_xml(Cursor::new(plist_bytes))?;

    let framework_plist_path = format!(
        "{archive_app_path}/Contents/Frameworks/Electron Framework.framework/Versions/A/Resources/Info.plist"
    );
    let electron_version = if archive_paths.contains(&framework_plist_path) {
        let bytes =
            utils::run_command_capture_bytes("7z", ["x", "-so"], dmg, Some(&framework_plist_path))?;
        let framework_plist = PlistValue::from_reader_xml(Cursor::new(bytes))?;
        utils::plist_string(&framework_plist, "CFBundleVersion")
    } else {
        None
    };

    let resources_prefix = format!("{archive_app_path}/Contents/Resources/");
    let mut native_files = archive_paths
        .iter()
        .filter_map(|full_path| {
            full_path
                .strip_prefix(&resources_prefix)
                .filter(|relative| {
                    relative.ends_with(".node")
                        || matches!(
                            *relative,
                            "codex" | "codex_chronicle" | "node" | "node_repl" | "rg"
                        )
                })
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    native_files.sort();

    Ok(DmgInspection {
        archive_app_path,
        app_name: utils::plist_string(&plist, "CFBundleDisplayName")
            .or_else(|| utils::plist_string(&plist, "CFBundleName"))
            .unwrap_or_else(|| "Codex".to_string()),
        bundle_identifier: utils::plist_string(&plist, "CFBundleIdentifier"),
        bundle_version: utils::plist_string(&plist, "CFBundleShortVersionString")
            .or_else(|| utils::plist_string(&plist, "CFBundleVersion")),
        electron_version,
        native_files,
    })
}

fn extract_dmg(dmg: &Path, workdir: &Path) -> Result<PipelineState> {
    let inspection = inspect_dmg(dmg)?;
    fs::create_dir_all(workdir)?;
    let extracted_root = workdir.join(DMG_EXTRACT_DIR);
    utils::recreate_dir(&extracted_root)?;
    utils::info(format!("extracting DMG into {}", extracted_root.display()));
    utils::run_command(
        "7z",
        vec![
            "x".to_string(),
            "-y".to_string(),
            dmg.display().to_string(),
            format!("-o{}", extracted_root.display()),
        ],
    )?;

    let app_root = extracted_root.join(&inspection.archive_app_path);
    let resources_dir = app_root.join("Contents/Resources");
    let app_asar = resources_dir.join("app.asar");
    let app_asar_unpacked = resources_dir.join("app.asar.unpacked");
    if !app_asar.exists() {
        bail!("expected {} to exist after extraction", app_asar.display());
    }
    utils::info(format!("found app bundle {}", app_root.display()));

    let unpacked_paths = utils::collect_unpacked_asar_paths(&app_asar)?
        .into_iter()
        .map(|path| utils::path_to_unix_string(&path))
        .collect();

    let state = PipelineState {
        dmg_path: dmg.to_path_buf(),
        workdir: workdir.to_path_buf(),
        archive_app_path: inspection.archive_app_path,
        extracted_root,
        app_root,
        resources_dir,
        app_asar,
        app_asar_unpacked,
        app_name: inspection.app_name,
        bundle_identifier: inspection.bundle_identifier,
        bundle_version: inspection.bundle_version,
        electron_version: inspection.electron_version,
        native_files: inspection.native_files,
        unpacked_paths,
        linux_runtime_dir: None,
        linux_app_dir: None,
        packaged_rpm: None,
    };
    state.save()?;
    Ok(state)
}

fn stage_linux_runtime(state: &mut PipelineState, config: &PipelineConfig) -> Result<()> {
    let electron_version = config
        .electron
        .version_override
        .clone()
        .or_else(|| state.electron_version.clone())
        .context("missing Electron version; set electron.version_override in the config")?;
    utils::info(format!("staging Electron runtime {electron_version}"));
    let electron_archive = obtain_electron_archive(&state.workdir, config, &electron_version)?;
    let linux_runtime_dir = state.workdir.join(LINUX_RUNTIME_DIR);
    let linux_app_dir = state.workdir.join(LINUX_APP_DIR);
    utils::recreate_dir(&linux_runtime_dir)?;
    utils::recreate_dir(&linux_app_dir)?;

    utils::run_command(
        "7z",
        vec![
            "x".to_string(),
            "-y".to_string(),
            electron_archive.display().to_string(),
            format!("-o{}", linux_runtime_dir.display()),
        ],
    )?;
    utils::copy_tree(&linux_runtime_dir, &linux_app_dir)?;
    let resources_dir = linux_app_dir.join("resources");
    fs::create_dir_all(&resources_dir)?;
    let default_app_asar = resources_dir.join("default_app.asar");
    if default_app_asar.exists() {
        fs::remove_file(default_app_asar)?;
    }

    utils::copy_tree(&state.resources_dir, &resources_dir)?;
    let electron_binary = linux_app_dir.join("electron");
    let target_binary = linux_app_dir.join(&config.app.binary_name);
    if electron_binary.exists() {
        if target_binary.exists() {
            fs::remove_file(&target_binary)?;
        }
        fs::rename(&electron_binary, &target_binary)?;
    }
    utils::make_executable(&target_binary)?;
    utils::info(format!("linux app staged at {}", linux_app_dir.display()));

    state.linux_runtime_dir = Some(linux_runtime_dir);
    state.linux_app_dir = Some(linux_app_dir);
    state.packaged_rpm = None;
    state.save()?;
    Ok(())
}

fn obtain_electron_archive(
    workdir: &Path,
    config: &PipelineConfig,
    electron_version: &str,
) -> Result<PathBuf> {
    if let Some(path) = &config.electron.archive {
        if !path.exists() {
            bail!(
                "configured electron archive {} does not exist",
                path.display()
            );
        }
        utils::info(format!(
            "using provided Electron archive {}",
            path.display()
        ));
        return Ok(path.clone());
    }

    let download_dir = workdir.join(DOWNLOADS_DIR);
    fs::create_dir_all(&download_dir)?;
    let archive_path = download_dir.join(format!("electron-v{electron_version}-linux-x64.zip"));
    if archive_path.exists() {
        utils::info(format!(
            "reusing cached Electron archive {}",
            archive_path.display()
        ));
        return Ok(archive_path);
    }

    let url = config.electron.download_url.clone().unwrap_or_else(|| {
        utils::default_electron_download_url(electron_version, &config.app.arch)
    });
    let temp_path = archive_path.with_extension("zip.part");
    download_to_path(&url, &temp_path, &archive_path)?;
    utils::info(format!("downloaded Electron archive from {url}"));
    Ok(archive_path)
}

fn patch_linux_app(state: &mut PipelineState, config: &PipelineConfig) -> Result<()> {
    let linux_app_dir = state
        .linux_app_dir
        .as_deref()
        .context("run stage-linux before patch")?;
    let resources_dir = linux_app_dir.join("resources");
    let staged_asar = resources_dir.join("app.asar");
    let staged_unpacked = resources_dir.join("app.asar.unpacked");
    if !staged_asar.exists() {
        bail!("missing staged app.asar at {}", staged_asar.display());
    }

    let asar_work_dir = state.workdir.join(APP_ASAR_WORK_DIR);
    utils::recreate_dir(&asar_work_dir)?;
    utils::info(format!(
        "extracting app.asar into {}",
        asar_work_dir.display()
    ));
    utils::extract_asar_to_dir(&staged_asar, &asar_work_dir)?;
    if staged_unpacked.exists() {
        utils::copy_tree(&staged_unpacked, &asar_work_dir)?;
    }

    strip_macos_only_asar_bits(&asar_work_dir)?;
    rebuild_native_modules(
        &asar_work_dir,
        state
            .electron_version
            .as_deref()
            .context("missing electron version for native rebuild")?,
        &state.workdir,
    )?;
    apply_reference_linux_patches(&asar_work_dir)?;
    apply_text_replacements(&asar_work_dir, &config.patch.text_replacements)?;

    if config.patch.strip_macos_resources {
        remove_matching_paths(linux_app_dir, &config.patch.remove_globs)?;
    }
    apply_required_replacements(&resources_dir, config)?;
    apply_extra_replacements(&resources_dir, &config.replacements.extra_files)?;
    write_linux_launcher(linux_app_dir, config)?;

    let unpacked_paths = utils::collect_repacked_unpacked_paths(&asar_work_dir)?;
    utils::recreate_dir(&staged_unpacked)?;
    utils::materialize_unpacked_files(&asar_work_dir, &staged_unpacked, &unpacked_paths)?;
    utils::repack_asar(
        &asar_work_dir,
        &staged_unpacked,
        &unpacked_paths,
        &staged_asar,
    )?;
    utils::info("patched Linux app payload");
    state.packaged_rpm = None;
    Ok(())
}

fn strip_macos_only_asar_bits(asar_root: &Path) -> Result<()> {
    let sparkle_dir = asar_root.join("node_modules/sparkle-darwin");
    if sparkle_dir.exists() {
        utils::remove_path(&sparkle_dir)?;
    }

    for entry in WalkDir::new(asar_root).follow_links(false) {
        let entry = entry?;
        if entry.file_type().is_file() && entry.file_name() == "sparkle.node" {
            utils::remove_path(entry.path())?;
        }
    }
    Ok(())
}

fn rebuild_native_modules(asar_root: &Path, electron_version: &str, workdir: &Path) -> Result<()> {
    let better_sqlite3_version =
        read_package_version(&asar_root.join("node_modules/better-sqlite3/package.json"))?;
    let node_pty_version =
        read_package_version(&asar_root.join("node_modules/node-pty/package.json"))?;
    utils::info(format!(
        "rebuilding native modules for Electron {electron_version}: better-sqlite3@{better_sqlite3_version}, node-pty@{node_pty_version}"
    ));

    let build_dir = workdir.join(NATIVE_BUILD_DIR);
    utils::recreate_dir(&build_dir)?;
    fs::write(build_dir.join("package.json"), "{\"private\":true}\n")?;

    utils::run_command_in_dir(
        "npm",
        &[
            "install",
            &format!("electron@{electron_version}"),
            "--save-dev",
            "--ignore-scripts",
        ],
        &build_dir,
    )?;
    utils::run_command_in_dir(
        "npm",
        &[
            "install",
            &format!("better-sqlite3@{better_sqlite3_version}"),
            &format!("node-pty@{node_pty_version}"),
            "--ignore-scripts",
        ],
        &build_dir,
    )?;
    utils::run_command_in_dir(
        "npx",
        &[
            "--yes",
            "@electron/rebuild",
            "-v",
            electron_version,
            "--force",
        ],
        &build_dir,
    )?;

    replace_dir(
        &asar_root.join("node_modules/better-sqlite3"),
        &build_dir.join("node_modules/better-sqlite3"),
    )?;
    replace_dir(
        &asar_root.join("node_modules/node-pty"),
        &build_dir.join("node_modules/node-pty"),
    )?;
    utils::info("native module rebuild completed");
    Ok(())
}

fn read_package_version(path: &Path) -> Result<String> {
    let value: JsonValue = serde_json::from_slice(&fs::read(path)?)?;
    value
        .get("version")
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned)
        .with_context(|| format!("missing version in {}", path.display()))
}

fn replace_dir(destination: &Path, source: &Path) -> Result<()> {
    if !source.exists() {
        bail!("replacement directory {} does not exist", source.display());
    }
    utils::remove_if_exists(destination)?;
    utils::copy_tree(source, destination)?;
    Ok(())
}

fn apply_reference_linux_patches(asar_root: &Path) -> Result<()> {
    let webview_assets_dir = asar_root.join("webview/assets");
    let icon_asset = fs::read_dir(&webview_assets_dir)
        .with_context(|| format!("missing {}", webview_assets_dir.display()))?
        .filter_map(|entry| entry.ok())
        .find_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            Regex::new(r"^app-.*\.png$")
                .ok()
                .and_then(|regex| regex.is_match(&name).then_some(name))
        })
        .context("could not find app icon asset under webview/assets")?;

    let build_dir = asar_root.join(".vite/build");
    let main_bundle = fs::read_dir(&build_dir)
        .with_context(|| format!("missing {}", build_dir.display()))?
        .filter_map(|entry| entry.ok())
        .find_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            Regex::new(r"^main(?:-[^.]+)?\.js$")
                .ok()
                .and_then(|regex| regex.is_match(&name).then_some(name))
        })
        .context("could not find main vite bundle")?;

    let target = build_dir.join(main_bundle);
    let current = fs::read_to_string(&target)?;
    let patched = patch::apply_linux_window_and_shell_patches(&current, &icon_asset);
    if patched != current {
        fs::write(&target, patched)?;
    }

    patch_asset_files(
        &webview_assets_dir,
        r"^code-theme-.*\.js$",
        patch::apply_linux_opaque_windows_default_patch,
    )?;
    patch_asset_files(
        &webview_assets_dir,
        r"^use-resolved-theme-variant-.*\.js$",
        patch::apply_linux_opaque_windows_default_patch,
    )?;

    let package_json_path = asar_root.join("package.json");
    let mut package_json: JsonValue = serde_json::from_slice(&fs::read(&package_json_path)?)?;
    if package_json.get("desktopName").and_then(JsonValue::as_str) != Some("codex-desktop.desktop")
    {
        package_json["desktopName"] = JsonValue::from("codex-desktop.desktop");
        fs::write(
            package_json_path,
            format!("{}\n", serde_json::to_string_pretty(&package_json)?),
        )?;
    }

    utils::info("applied Linux UI/runtime patches inside app.asar");
    Ok(())
}

fn patch_asset_files(root: &Path, pattern: &str, patcher: fn(&str) -> String) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let regex = Regex::new(pattern)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !regex.is_match(&file_name) {
            continue;
        }
        let current = fs::read_to_string(entry.path())?;
        let patched = patcher(&current);
        if patched != current {
            fs::write(entry.path(), patched)?;
        }
    }
    Ok(())
}

fn write_linux_launcher(linux_app_dir: &Path, config: &PipelineConfig) -> Result<()> {
    let launcher_path = linux_app_dir.join("start.sh");
    fs::write(
        &launcher_path,
        build_launcher_script(&config.app.binary_name, &config.app.package_name),
    )?;
    utils::make_executable(&launcher_path)?;

    let launcher_support_dir = linux_app_dir.join(".codex-linux");
    fs::create_dir_all(&launcher_support_dir)?;
    if let Some(icon) = rpm::resolve_icon_path(config, linux_app_dir) {
        let icon_dest = launcher_support_dir.join(format!("{}.png", config.app.package_name));
        utils::copy_path(&icon, &icon_dest)?;
    }

    // Write bundled custom icons for tray and window support on Linux.
    let resources_dir = linux_app_dir.join("resources");
    fs::create_dir_all(&resources_dir)?;
    fs::write(resources_dir.join("icon.png"), ICON_256)?;
    fs::write(resources_dir.join("icon@2x.png"), ICON_512)?;

    utils::info(format!("wrote launcher {}", launcher_path.display()));
    Ok(())
}

fn build_launcher_script(binary_name: &str, package_name: &str) -> String {
    format!(
        r#"#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WEBVIEW_DIR="$SCRIPT_DIR/content/webview"
LOG_DIR="${{XDG_CACHE_HOME:-$HOME/.cache}}/{package_name}"
LOG_FILE="$LOG_DIR/launcher.log"
APP_STATE_DIR="${{XDG_STATE_HOME:-$HOME/.local/state}}/{package_name}"
APP_PID_FILE="$APP_STATE_DIR/app.pid"
APP_NOTIFICATION_ICON_NAME="{package_name}"
APP_NOTIFICATION_ICON_BUNDLE="$SCRIPT_DIR/.codex-linux/$APP_NOTIFICATION_ICON_NAME.png"

mkdir -p "$LOG_DIR" "$APP_STATE_DIR"
exec >>"$LOG_FILE" 2>&1

find_codex_cli() {{
    local candidate=""
    for candidate in \
        "${{CODEX_CLI_PATH:-}}" \
        "$(command -v codex 2>/dev/null || true)" \
        "$HOME/.local/bin/codex" \
        "$HOME/.npm-global/bin/codex" \
        "/usr/local/bin/codex" \
        "/usr/bin/codex"
    do
        if [ -n "$candidate" ] && [ -x "$candidate" ]; then
            echo "$candidate"
            return 0
        fi
    done
    return 1
}}

resolve_notification_icon() {{
    if [ -f "$APP_NOTIFICATION_ICON_BUNDLE" ]; then
        echo "$APP_NOTIFICATION_ICON_BUNDLE"
    else
        echo "$APP_NOTIFICATION_ICON_NAME"
    fi
}}

notify_error() {{
    local message="$1"
    local icon
    icon="$(resolve_notification_icon)"
    echo "$message"
    if command -v notify-send >/dev/null 2>&1; then
        notify-send -a "Codex Desktop" -i "$icon" "Codex Desktop" "$message" || true
    fi
}}

wait_for_webview_server() {{
    local attempts=50
    while [ "$attempts" -gt 0 ]; do
        if python3 - <<'PY'
import socket
s = socket.socket()
s.settimeout(0.2)
try:
    s.connect(("127.0.0.1", 5175))
except OSError:
    raise SystemExit(1)
finally:
    s.close()
PY
        then
            return 0
        fi
        attempts=$((attempts - 1))
        sleep 0.2
    done
    return 1
}}

verify_webview_origin() {{
    python3 - "$1" <<'PY'
import sys, urllib.request
url = sys.argv[1]
required_markers = ("<title>Codex</title>", "startup-loader")
with urllib.request.urlopen(url, timeout=2) as response:
    body = response.read(8192).decode("utf-8", "ignore")
missing = [marker for marker in required_markers if marker not in body]
if missing:
    raise SystemExit(
        f"Webview origin validation failed for {{url}}; missing markers: {{', '.join(missing)}}"
    )
PY
}}

if [ -d "$WEBVIEW_DIR" ] && [ "$(ls -A "$WEBVIEW_DIR" 2>/dev/null)" ]; then
    pkill -f "http.server 5175" 2>/dev/null || true
    cd "$WEBVIEW_DIR"
    nohup python3 -m http.server 5175 >/dev/null 2>&1 &
    HTTP_PID=$!
    trap "kill $HTTP_PID 2>/dev/null" EXIT

    if ! wait_for_webview_server; then
        notify_error "Codex Desktop webview server did not become ready on port 5175."
        exit 1
    fi

    if ! verify_webview_origin "http://127.0.0.1:5175/index.html"; then
        notify_error "Codex Desktop webview origin validation failed."
        exit 1
    fi
fi

if [ -z "${{CODEX_CLI_PATH:-}}" ]; then
    CODEX_CLI_PATH="$(find_codex_cli || true)"
    export CODEX_CLI_PATH
fi
export CHROME_DESKTOP="${{CHROME_DESKTOP:-{package_name}.desktop}}"

if [ -z "${{CODEX_CLI_PATH:-}}" ]; then
    notify_error "Codex CLI not found. Install with: npm i -g @openai/codex or npm i -g --prefix ~/.local @openai/codex"
    exit 1
fi

cd "$SCRIPT_DIR"
echo "$$" > "$APP_PID_FILE"
exec "$SCRIPT_DIR/{binary_name}" \
    --no-sandbox \
    --class={package_name} \
    --app-id={package_name} \
    --ozone-platform-hint=auto \
    --disable-gpu-sandbox \
    --disable-gpu-compositing \
    --enable-features=WaylandWindowDecorations \
    "$@"
"#
    )
}

fn apply_required_replacements(resources_dir: &Path, config: &PipelineConfig) -> Result<()> {
    let replacements = [
        ("resources/codex", config.replacements.codex_bin.as_ref()),
        (
            "resources/codex_chronicle",
            config.replacements.chronicle_bin.as_ref(),
        ),
        ("resources/node", config.replacements.node_bin.as_ref()),
        (
            "resources/node_repl",
            config.replacements.node_repl_bin.as_ref(),
        ),
        ("resources/rg", config.replacements.rg_bin.as_ref()),
        (
            "resources/app.asar.unpacked/node_modules/node-pty/build/Release/pty.node",
            config.replacements.pty_node.as_ref(),
        ),
        (
            "resources/app.asar.unpacked/node_modules/better-sqlite3/build/Release/better_sqlite3.node",
            config.replacements.better_sqlite3_node.as_ref(),
        ),
    ];

    for (target, source) in replacements {
        if let Some(source) = source {
            replace_file(resources_dir, target, source)?;
        }
    }
    Ok(())
}

fn apply_extra_replacements(
    resources_dir: &Path,
    replacements: &BTreeMap<String, PathBuf>,
) -> Result<()> {
    for (target, source) in replacements {
        replace_file(resources_dir, target, source)?;
    }
    Ok(())
}

fn replace_file(resources_dir: &Path, target: &str, source: &Path) -> Result<()> {
    if !source.exists() {
        bail!("replacement source {} does not exist", source.display());
    }
    let relative = target
        .strip_prefix("resources/")
        .ok_or_else(|| anyhow!("replacement target must start with resources/: {target}"))?;
    let destination = resources_dir.join(relative);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    if destination.exists() {
        utils::remove_path(&destination)?;
    }
    utils::copy_path(source, &destination)?;
    utils::make_executable_if_needed(source, &destination)?;
    Ok(())
}

fn apply_text_replacements(root: &Path, replacements: &[TextReplacement]) -> Result<()> {
    if replacements.is_empty() || !root.exists() {
        return Ok(());
    }
    let globset = compile_replacement_globs(replacements)?;
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(root)?;
        let relative_str = utils::path_to_unix_string(relative);
        let bytes = fs::read(entry.path())?;
        let Ok(mut text) = String::from_utf8(bytes) else {
            continue;
        };
        let mut changed = false;
        for (index, replacement) in replacements.iter().enumerate() {
            if let Some(globset) = &globset
                && !globset[index].is_match(&relative_str)
            {
                continue;
            }
            if text.contains(&replacement.find) {
                text = text.replace(&replacement.find, &replacement.replace_with);
                changed = true;
            }
        }
        if changed {
            fs::write(entry.path(), text)?;
        }
    }
    Ok(())
}

fn compile_replacement_globs(replacements: &[TextReplacement]) -> Result<Option<Vec<GlobSet>>> {
    if replacements.iter().all(|item| item.path_glob.is_none()) {
        return Ok(None);
    }
    let mut compiled = Vec::with_capacity(replacements.len());
    for replacement in replacements {
        if let Some(glob) = &replacement.path_glob {
            let mut builder = GlobSetBuilder::new();
            builder.add(Glob::new(glob)?);
            compiled.push(builder.build()?);
        } else {
            let mut builder = GlobSetBuilder::new();
            builder.add(Glob::new("**")?);
            compiled.push(builder.build()?);
        }
    }
    Ok(Some(compiled))
}

fn remove_matching_paths(root: &Path, globs: &[String]) -> Result<()> {
    if globs.is_empty() || !root.exists() {
        return Ok(());
    }
    let matcher = build_globset(globs)?;
    let mut paths = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path() != root)
        .map(|entry| entry.into_path())
        .collect::<Vec<_>>();
    paths.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in paths {
        let relative = path.strip_prefix(root)?;
        if matcher.is_match(utils::path_to_unix_string(relative)) && path.exists() {
            utils::remove_path(&path)?;
        }
    }
    Ok(())
}

fn build_globset(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(Glob::new(pattern)?);
    }
    Ok(builder.build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar::AsarReader;
    use std::collections::BTreeSet;
    use tempfile::tempdir;

    #[test]
    fn sample_config_round_trips() -> Result<()> {
        let toml = toml::to_string_pretty(&PipelineConfig::default())?;
        let parsed: PipelineConfig = toml::from_str(&toml)?;
        assert_eq!(parsed.app.package_name, "codex-desktop");
        Ok(())
    }

    #[test]
    fn asar_round_trip_from_extracted_dir() -> Result<()> {
        let dir = tempdir()?;
        let source_asar = dir.path().join("source.asar");
        let extract_dir = dir.path().join("extract");
        let unpacked_dir = dir.path().join("source.asar.unpacked");
        fs::create_dir_all(&extract_dir)?;
        fs::create_dir_all(&unpacked_dir)?;

        let mut writer = asar::AsarWriter::new();
        writer.write_file("main.js", b"console.log('hello')", false)?;
        writer.write_file("bin/tool", b"#!/bin/sh\necho hi\n", true)?;
        writer.finalize(fs::File::create(&source_asar)?)?;

        utils::extract_asar_to_dir(&source_asar, &extract_dir)?;
        let rebuilt = dir.path().join("rebuilt.asar");
        utils::repack_asar(&extract_dir, &unpacked_dir, &BTreeSet::new(), &rebuilt)?;

        let rebuilt_bytes = fs::read(&rebuilt)?;
        let reader = AsarReader::new(&rebuilt_bytes, None)?;
        assert_eq!(
            reader
                .read(Path::new("main.js"))
                .context("missing main.js")?
                .data(),
            b"console.log('hello')"
        );
        assert_eq!(
            reader
                .read(Path::new("bin/tool"))
                .context("missing tool")?
                .data(),
            b"#!/bin/sh\necho hi\n"
        );
        Ok(())
    }

    #[test]
    fn rpm_package_is_created() -> Result<()> {
        let dir = tempdir()?;
        let linux_app_dir = dir.path().join("linux-app");
        let resources_dir = linux_app_dir.join("resources");
        fs::create_dir_all(&resources_dir)?;
        let binary = linux_app_dir.join("codex-desktop");
        fs::write(&binary, "#!/bin/sh\necho codex\n")?;
        utils::make_executable(&binary)?;
        fs::write(resources_dir.join("codexTemplate.png"), b"png")?;

        let mut state = PipelineState {
            dmg_path: dir.path().join("Codex.dmg"),
            workdir: dir.path().to_path_buf(),
            archive_app_path: "Codex Installer/Codex.app".to_string(),
            extracted_root: dir.path().join("dmg"),
            app_root: dir.path().join("dmg/Codex.app"),
            resources_dir: dir.path().join("dmg/Codex.app/Contents/Resources"),
            app_asar: dir.path().join("dmg/Codex.app/Contents/Resources/app.asar"),
            app_asar_unpacked: dir
                .path()
                .join("dmg/Codex.app/Contents/Resources/app.asar.unpacked"),
            app_name: "Codex".to_string(),
            bundle_identifier: Some("com.openai.codex".to_string()),
            bundle_version: Some("1.2.3".to_string()),
            electron_version: Some("41.2.0".to_string()),
            native_files: Vec::new(),
            unpacked_paths: Vec::new(),
            linux_runtime_dir: Some(dir.path().join("linux-runtime")),
            linux_app_dir: Some(linux_app_dir),
            packaged_rpm: None,
        };
        let config = PipelineConfig::default();
        let rpm_path = rpm::build_rpm_package(&mut state, &config, dir.path())?;
        assert!(rpm_path.exists());
        assert_eq!(
            rpm_path.extension().and_then(|ext| ext.to_str()),
            Some("rpm")
        );
        Ok(())
    }

    #[test]
    fn linux_ui_patch_injects_expected_markers() {
        let source = "var sa=Mi({id:`fileManager`,label:`Finder`,icon:`apps/finder.png`,kind:`fileManager`,darwin:{detect:()=>`open`,args:e=>ai(e)},win32:{label:`File Explorer`,icon:`apps/file-explorer.png`,detect:ca,args:e=>ai(e),open:async({path:e})=>la(e)}});function ca(){}var sb={id:`systemDefault`,linux:{detect:()=>`system-default`}};async function Wa(){}...process.platform===`win32`?{autoHideMenuBar:!0}:{},process.platform===`win32`&&D.removeMenu(),)}),D.once(`ready-to-show`,()=>{}),x=`#00000000`,y=`#000000`,z=`#f9f9f9`,foo({prefersDarkColors:a}){return b===`win32`?{backgroundMaterial:`mica`}:{backgroundColor:x,backgroundMaterial:null}}";
        let patched = patch::apply_linux_window_and_shell_patches(source, "app-icon.png");
        assert!(patched.contains("process.platform===`linux`&&D.setMenuBarVisibility(!1),"));
        assert!(patched.contains("process.platform===`linux`&&D.setIcon("));
        assert!(patched.contains("linux:{label:`File Manager`"));
    }

    #[test]
    fn launcher_script_contains_linux_runtime_flags() {
        let script = build_launcher_script("codex-desktop", "codex-desktop");
        assert!(script.contains("--no-sandbox"));
        assert!(script.contains("--ozone-platform-hint=auto"));
        assert!(script.contains("python3 -m http.server 5175"));
        assert!(script.contains("CODEX_CLI_PATH"));
    }

    #[test]
    fn linux_quit_dialog_patch_dedupes_heading() {
        let source = r#"t.dialog.showMessageBoxSync({type:`warning`,buttons:[`Quit`,`Cancel`],defaultId:0,cancelId:1,noLink:!0,title:`Quit ${o}?`,message:`Quit ${o}?`,detail:`Any local threads`})"#;
        let patched = patch::apply_linux_quit_dialog_patch(source);
        assert!(patched.contains("title:process.platform===`linux`?o:`Quit ${o}?`"));
        assert!(!patched.contains("title:`Quit ${o}?`,message:`Quit ${o}?`"));
    }

    #[test]
    fn linux_tray_patch_enables_tray() {
        let source = r#"async function ub(n){return process.platform!==`win32`&&process.platform!==`darwin`?null:(sb=!0}...T&&oe();"#;
        let patched = patch::apply_linux_tray_patch(source);
        assert!(patched.contains("process.platform!==`win32`&&process.platform!==`darwin`&&process.platform!==`linux`?null"));
        assert!(patched.contains("(T||process.platform===`linux`)&&oe();"));
    }

    #[test]
    fn linux_tray_interaction_patch_uses_menu_on_click() {
        let source = r#"this.tray.on(`click`,()=>{this.onTrayButtonClick()}),this.tray.on(`right-click`,()=>{this.openNativeTrayMenu()})...case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads;return...openNativeTrayMenu(){let e=t.Menu.buildFromTemplate(this.getNativeTrayMenuItems());this.tray.popUpContextMenu(e)}"#;
        let patched = patch::apply_linux_tray_interaction_patch(source);
        assert!(patched.contains("this.tray.on(`click`,e=>{if(process.platform===`linux`&&(e?.button===`right`||e?.button===2)){this.openNativeTrayMenu();return}this.onTrayButtonClick()})"));
        assert!(patched.contains("process.platform===`linux`&&this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()})"));
        assert!(!patched.contains("this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()))...case"));
        assert!(patched.contains("case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads,process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()));return"));
        assert!(patched.contains("process.platform===`linux`?(this.tray.setContextMenu(e),this.tray.popUpContextMenu()):this.tray.popUpContextMenu(e)"));
    }

    #[test]
    fn linux_tray_interaction_patch_removes_constructor_context_menu_regression() {
        let source = r#"this.tray.on(`click`,e=>{if(process.platform===`linux`&&(e?.button===`right`||e?.button===2)){this.openNativeTrayMenu();return}this.onTrayButtonClick()}),this.tray.on(`right-click`,()=>{this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()))...case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads,process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()));return"#;
        let patched = patch::apply_linux_tray_interaction_patch(source);
        assert!(patched.contains("process.platform===`linux`&&this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()})...case"));
        assert!(patched.contains("case`tray-menu-threads-changed`:this.trayMenuThreads=e.trayMenuThreads,process.platform===`linux`&&this.tray.setContextMenu(t.Menu.buildFromTemplate(this.getNativeTrayMenuItems()));return"));
        assert!(!patched.contains("this.tray.on(`mouse-up`,e=>{(e?.button===`right`||e?.button===2)&&this.openNativeTrayMenu()}),process.platform===`linux`&&this.tray.setContextMenu"));
    }

    #[test]
    fn linux_tray_menu_patch_injects_requested_items() {
        let source = r#"return[...h,...h.length>0?[{type:`separator`}]:[],{label:this.nativeIntl.formatMessage({messageId:$h,defaultMessage:eg}),click:()=>{this.onTrayMenuOpenNewThread()}},...m==null?[]:[m],{type:`separator`},{label:this.nativeIntl.formatMessage({messageId:Zh,defaultMessage:Qh,values:{appName:this.appName}}),click:()=>{this.onTrayMenuOpenMainWindow()}},{type:`separator`},{label:Cg(this.appName),click:()=>{t.app.quit()}}]}}"#;
        let patched = patch::apply_linux_tray_menu_patch(source);
        assert!(patched.contains("process.platform===`linux`"));
        assert!(patched.contains("Copy app info: ${this.appName} ${t.app.getVersion()}"));
        assert!(patched.contains("{label:`Reload`"));
        assert!(patched.contains("{label:`Open ${this.appName} window`"));
        assert!(patched.contains("{label:`Open companion window`"));
        assert!(!patched.contains("{label:`Log out`"));
    }
}
