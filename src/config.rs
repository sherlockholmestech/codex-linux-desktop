use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PipelineConfig {
    pub app: AppConfig,
    pub electron: ElectronConfig,
    pub replacements: ReplacementConfig,
    pub patch: PatchConfig,
    pub rpm: RpmConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub display_name: String,
    pub package_name: String,
    pub binary_name: String,
    pub license: String,
    pub summary: String,
    pub description: String,
    pub vendor: String,
    pub packager: String,
    pub homepage: Option<String>,
    pub arch: String,
    pub desktop_categories: Vec<String>,
    pub startup_wm_class: Option<String>,
    pub url_schemes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ElectronConfig {
    pub version_override: Option<String>,
    pub archive: Option<PathBuf>,
    pub download_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReplacementConfig {
    pub codex_bin: Option<PathBuf>,
    pub chronicle_bin: Option<PathBuf>,
    pub node_bin: Option<PathBuf>,
    pub node_repl_bin: Option<PathBuf>,
    pub rg_bin: Option<PathBuf>,
    pub pty_node: Option<PathBuf>,
    pub better_sqlite3_node: Option<PathBuf>,
    pub extra_files: BTreeMap<String, PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PatchConfig {
    pub strip_macos_resources: bool,
    pub remove_globs: Vec<String>,
    pub text_replacements: Vec<TextReplacement>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TextReplacement {
    pub path_glob: Option<String>,
    pub find: String,
    pub replace_with: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RpmConfig {
    pub release: String,
    pub install_prefix: String,
    pub icon_png: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineState {
    pub dmg_path: PathBuf,
    pub workdir: PathBuf,
    pub archive_app_path: String,
    pub extracted_root: PathBuf,
    pub app_root: PathBuf,
    pub resources_dir: PathBuf,
    pub app_asar: PathBuf,
    pub app_asar_unpacked: PathBuf,
    pub app_name: String,
    pub bundle_identifier: Option<String>,
    pub bundle_version: Option<String>,
    pub electron_version: Option<String>,
    pub native_files: Vec<String>,
    pub unpacked_paths: Vec<String>,
    pub linux_runtime_dir: Option<PathBuf>,
    pub linux_app_dir: Option<PathBuf>,
    pub packaged_rpm: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmgInspection {
    pub archive_app_path: String,
    pub app_name: String,
    pub bundle_identifier: Option<String>,
    pub bundle_version: Option<String>,
    pub electron_version: Option<String>,
    pub native_files: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            display_name: "Codex".to_string(),
            package_name: "codex-desktop".to_string(),
            binary_name: "codex-desktop".to_string(),
            license: "LicenseRef-Proprietary".to_string(),
            summary: "Codex desktop client repackaged for Linux".to_string(),
            description: "Codex desktop application repackaged from the macOS bundle for Linux."
                .to_string(),
            vendor: "OpenAI".to_string(),
            packager: "OpenAI".to_string(),
            homepage: None,
            arch: "x86_64".to_string(),
            desktop_categories: vec!["Development".to_string()],
            startup_wm_class: Some("codex-desktop".to_string()),
            url_schemes: vec!["codex".to_string()],
        }
    }
}

impl Default for PatchConfig {
    fn default() -> Self {
        Self {
            strip_macos_resources: true,
            remove_globs: vec![
                "resources/native/sparkle.node".to_string(),
                "resources/native/launch-services-helper".to_string(),
                "resources/electron.icns".to_string(),
                "resources/Assets.car".to_string(),
                "resources/*.lproj".to_string(),
                "resources/*.lproj/**".to_string(),
            ],
            text_replacements: Vec::new(),
        }
    }
}

impl Default for RpmConfig {
    fn default() -> Self {
        Self {
            release: "1".to_string(),
            install_prefix: "/opt/codex-desktop".to_string(),
            icon_png: None,
        }
    }
}
