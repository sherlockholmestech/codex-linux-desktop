use crate::config::{PipelineConfig, PipelineState};
use crate::utils::{
    copy_path, copy_tree, info, make_executable, path_to_unix_string, recreate_dir, run_command,
};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const DESKTOP_ICON_BYTES: &[u8] =
    include_bytes!("icons/icnsFile_ab5748f143a923ef2d12f65d8cfc8c5d_Codex_512x512x32.png");

pub fn build_rpm_package(
    state: &mut PipelineState,
    config: &PipelineConfig,
    outdir: &Path,
) -> Result<PathBuf> {
    let linux_app_dir = state
        .linux_app_dir
        .as_deref()
        .context("run patch before package-rpm")?;
    if !linux_app_dir.exists() {
        bail!("missing linux app dir {}", linux_app_dir.display());
    }
    std::fs::create_dir_all(outdir)?;
    info(format!("building RPM into {}", outdir.display()));
    let topdir = state.workdir.join("rpmbuild");
    let topdir = if topdir.is_absolute() {
        topdir
    } else {
        std::env::current_dir()?.join(topdir)
    };
    recreate_dir(&topdir)?;
    for name in ["BUILD", "BUILDROOT", "RPMS", "SOURCES", "SPECS", "SRPMS"] {
        std::fs::create_dir_all(topdir.join(name))?;
    }

    let payload_root = topdir.join("SOURCES/payload");
    let file_entries = stage_rpm_payload(&payload_root, linux_app_dir, config)?;
    let spec_path = topdir
        .join("SPECS")
        .join(format!("{}.spec", config.app.package_name));
    std::fs::write(
        &spec_path,
        build_rpm_spec(
            state.bundle_version.as_deref().unwrap_or("0.0.0"),
            config,
            &file_entries,
        ),
    )?;

    run_command(
        "rpmbuild",
        vec![
            "-bb".to_string(),
            spec_path.display().to_string(),
            "--define".to_string(),
            format!("_topdir {}", topdir.display()),
            "--define".to_string(),
            "%debug_package %{nil}".to_string(),
            "--define".to_string(),
            "_build_id_links none".to_string(),
        ],
    )?;

    let rpm_path = find_built_rpm(&topdir.join("RPMS"), outdir)?;
    info(format!("built RPM {}", rpm_path.display()));
    state.packaged_rpm = Some(rpm_path.clone());
    Ok(rpm_path)
}

pub fn resolve_icon_path(config: &PipelineConfig, linux_app_dir: &Path) -> Option<PathBuf> {
    config
        .rpm
        .icon_png
        .clone()
        .filter(|path| path.exists())
        .or_else(|| {
            let fallback = linux_app_dir.join("resources/icon.png");
            if fallback.exists() {
                return Some(fallback);
            }
            let fallback = linux_app_dir.join("resources/icon@2x.png");
            if fallback.exists() {
                return Some(fallback);
            }
            let fallback = linux_app_dir.join("resources/codexTemplate.png");
            fallback.exists().then_some(fallback)
        })
}

pub fn build_desktop_entry(config: &PipelineConfig) -> String {
    let categories = if config.app.desktop_categories.is_empty() {
        "Development;".to_string()
    } else {
        format!("{};", config.app.desktop_categories.join(";"))
    };
    let mime_types = if config.app.url_schemes.is_empty() {
        String::new()
    } else {
        format!(
            "MimeType={};\n",
            config
                .app
                .url_schemes
                .iter()
                .map(|scheme| format!("x-scheme-handler/{scheme}"))
                .collect::<Vec<_>>()
                .join(";")
        )
    };
    let startup = config
        .app
        .startup_wm_class
        .as_ref()
        .map(|value| format!("StartupWMClass={value}\n"))
        .unwrap_or_default();
    format!(
        "[Desktop Entry]\nName={}\nComment=Run Codex Desktop on Linux\nExec=env BAMF_DESKTOP_FILE_HINT=/usr/share/applications/{}.desktop CHROME_DESKTOP={}.desktop /usr/bin/{} %U\nIcon={}\nTerminal=false\nType=Application\nCategories={categories}\nStartupNotify=true\n{startup}X-GNOME-WMClass={}\n{mime_types}",
        config.app.display_name,
        config.app.package_name,
        config.app.package_name,
        config.app.binary_name,
        config.app.package_name,
        config
            .app
            .startup_wm_class
            .as_deref()
            .unwrap_or("codex-desktop")
    )
}

pub fn stage_rpm_payload(
    payload_root: &Path,
    linux_app_dir: &Path,
    config: &PipelineConfig,
) -> Result<Vec<String>> {
    recreate_dir(payload_root)?;

    let install_root = payload_root.join(
        PathBuf::from(&config.rpm.install_prefix)
            .strip_prefix("/")
            .unwrap_or_else(|_| Path::new(&config.rpm.install_prefix)),
    );
    copy_tree(linux_app_dir, &install_root)?;

    let wrapper_path = payload_root.join("usr/bin").join(&config.app.binary_name);
    std::fs::create_dir_all(wrapper_path.parent().context("wrapper parent missing")?)?;
    std::fs::write(
        &wrapper_path,
        format!(
            "#!/bin/sh\nexec \"{}/start.sh\" \"$@\"\n",
            config.rpm.install_prefix
        ),
    )?;
    make_executable(&wrapper_path)?;

    let desktop_path = payload_root
        .join("usr/share/applications")
        .join(format!("{}.desktop", config.app.package_name));
    std::fs::create_dir_all(desktop_path.parent().context("desktop parent missing")?)?;
    std::fs::write(&desktop_path, build_desktop_entry(config))?;

    if let Some(icon_source) = resolve_icon_path(config, linux_app_dir) {
        let icon_path = payload_root
            .join("usr/share/pixmaps")
            .join(format!("{}.png", config.app.package_name));
        copy_path(&icon_source, &icon_path)?;
    } else {
        let icon_path = payload_root
            .join("usr/share/pixmaps")
            .join(format!("{}.png", config.app.package_name));
        if let Some(parent) = icon_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&icon_path, DESKTOP_ICON_BYTES)?;
    }

    collect_rpm_file_entries(payload_root)
}

fn collect_rpm_file_entries(root: &Path) -> Result<Vec<String>> {
    let mut entries = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).sort_by_file_name() {
        let entry = entry?;
        if entry.path() == root {
            continue;
        }
        let relative = entry.path().strip_prefix(root)?;
        let absolute = escape_rpm_file_path(&format!("/{}", path_to_unix_string(relative)));
        let metadata = std::fs::symlink_metadata(entry.path())?;
        if metadata.file_type().is_dir() {
            entries.push(format!("%dir {}", absolute));
        } else {
            entries.push(absolute);
        }
    }
    Ok(entries)
}

fn escape_rpm_file_path(path: &str) -> String {
    path.replace(' ', r"\ ")
}

pub fn build_rpm_spec(version: &str, config: &PipelineConfig, file_entries: &[String]) -> String {
    let url = config
        .app
        .homepage
        .clone()
        .unwrap_or_else(|| "https://openai.com/".to_string());
    let description = config.app.description.replace('%', "%%");
    let summary = config.app.summary.replace('%', "%%");
    format!(
        "%global debug_package %{{nil}}\n%global __strip /bin/true\n%global _build_id_links none\n\nName: {name}\nVersion: {version}\nRelease: {release}\nSummary: {summary}\nLicense: {license}\nURL: {url}\nVendor: {vendor}\nPackager: {packager}\nBuildArch: {arch}\nAutoReqProv: no\n\n%description\n{description}\n\n%prep\n\n%build\n\n%install\nmkdir -p %{{buildroot}}\ncp -a {payload_path}/. %{{buildroot}}/\n\n%files\n{files}\n",
        name = config.app.package_name,
        version = version,
        release = config.rpm.release,
        summary = summary,
        license = config.app.license,
        url = url,
        vendor = config.app.vendor.replace('%', "%%"),
        packager = config.app.packager.replace('%', "%%"),
        arch = config.app.arch,
        description = description,
        payload_path = shell_escape_for_spec("%{_sourcedir}/payload"),
        files = file_entries.join("\n"),
    )
}

fn shell_escape_for_spec(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn find_built_rpm(search_root: &Path, outdir: &Path) -> Result<PathBuf> {
    let rpm_path = WalkDir::new(search_root)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.into_path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("rpm"))
        .with_context(|| format!("no RPM found under {}", search_root.display()))?;
    let final_path = outdir.join(rpm_path.file_name().context("built RPM missing filename")?);
    if rpm_path != final_path {
        std::fs::copy(&rpm_path, &final_path)?;
    }
    Ok(final_path)
}
