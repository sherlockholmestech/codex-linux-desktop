use anyhow::{Context, Result, anyhow, bail};
use asar::{AsarReader, Header};
use plist::Value as PlistValue;
use regex::Regex;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use walkdir::WalkDir;

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

pub fn info(message: impl AsRef<str>) {
    eprintln!("[info] {}", message.as_ref());
}

pub fn run_command_capture(
    tool: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    file: &Path,
) -> Result<String> {
    let output = Command::new(tool)
        .args(args)
        .arg(file)
        .output()
        .with_context(|| format!("failed to run {tool}"))?;
    if !output.status.success() {
        bail!(
            "{tool} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?)
}

pub fn run_command_capture_bytes(
    tool: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    file: &Path,
    archive_path: Option<&str>,
) -> Result<Vec<u8>> {
    let mut command = Command::new(tool);
    command.args(args).arg(file);
    if let Some(archive_path) = archive_path {
        command.arg(archive_path);
    }
    let output = command
        .output()
        .with_context(|| format!("failed to run {tool}"))?;
    if !output.status.success() {
        bail!(
            "{tool} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

pub fn run_command(tool: &str, args: Vec<String>) -> Result<()> {
    let output = Command::new(tool)
        .args(&args)
        .output()
        .with_context(|| format!("failed to run {tool}"))?;
    if !output.status.success() {
        bail!(
            "{tool} failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub fn run_command_in_dir(tool: &str, args: &[&str], dir: &Path) -> Result<()> {
    let output = Command::new(tool)
        .current_dir(dir)
        .args(args)
        .output()
        .with_context(|| format!("failed to run {tool} in {}", dir.display()))?;
    if !output.status.success() {
        bail!(
            "{tool} failed in {}: {}\n{}",
            dir.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub fn recreate_dir(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    fs::create_dir_all(path)?;
    Ok(())
}

pub fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name() {
        let entry = entry?;
        let relative = entry.path().strip_prefix(source)?;
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = destination.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            copy_path(entry.path(), &target)?;
        }
    }
    Ok(())
}

pub fn copy_path(source: &Path, destination: &Path) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        remove_if_exists(destination)?;
        let link = fs::read_link(source)?;
        create_symlink(destination, &link)?;
    } else if metadata.file_type().is_file() {
        fs::copy(source, destination)?;
        fs::set_permissions(destination, metadata.permissions())?;
    } else if metadata.file_type().is_dir() {
        fs::create_dir_all(destination)?;
    }
    Ok(())
}

pub fn remove_if_exists(path: &Path) -> Result<()> {
    if path.exists() || fs::symlink_metadata(path).is_ok() {
        remove_path(path)?;
    }
    Ok(())
}

pub fn remove_path(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(unix)]
pub fn create_symlink(destination: &Path, target: &Path) -> Result<()> {
    remove_if_exists(destination)?;
    symlink(target, destination)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn create_symlink(destination: &Path, _target: &Path) -> Result<()> {
    bail!(
        "symlink support requires unix for {}",
        destination.display()
    )
}

#[cfg(unix)]
pub fn is_executable(path: &Path) -> Result<bool> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub fn is_executable(_path: &Path) -> Result<bool> {
    Ok(false)
}

#[cfg(unix)]
pub fn make_executable(path: &Path) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

pub fn make_executable_if_needed(source: &Path, destination: &Path) -> Result<()> {
    if is_executable(source)? {
        make_executable(destination)?;
    }
    Ok(())
}

pub fn path_to_unix_string(path: &Path) -> String {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn plist_string(plist: &PlistValue, key: &str) -> Option<String> {
    plist
        .as_dictionary()
        .and_then(|dict| dict.get(key))
        .and_then(PlistValue::as_string)
        .map(ToOwned::to_owned)
}

pub fn parse_7z_listing(listing: &str) -> Result<Vec<String>> {
    let line_re = Regex::new(
        r"^\d{4}-\d{2}-\d{2}\s+\d{2}:\d{2}:\d{2}\s+\S+\s+(?:\d+\s+\d+\s+)?(?P<path>.+)$",
    )?;
    Ok(listing
        .lines()
        .filter_map(|line| line_re.captures(line))
        .map(|capture| capture["path"].trim().to_string())
        .collect())
}

pub fn default_electron_download_url(version: &str, arch: &str) -> String {
    let asset_arch = match arch {
        "x86_64" => "x64",
        "arm64" => "arm64",
        other => other,
    };
    format!(
        "https://github.com/electron/electron/releases/download/v{version}/electron-v{version}-linux-{asset_arch}.zip"
    )
}

pub fn extract_asar_to_dir(asar_path: &Path, output_dir: &Path) -> Result<()> {
    let asar_bytes = fs::read(asar_path)?;
    let reader = AsarReader::new(&asar_bytes, Some(asar_path.to_path_buf()))?;
    let unpacked = collect_unpacked_asar_paths(asar_path)?;
    for (path, file) in reader.files() {
        if unpacked.contains(path) {
            continue;
        }
        let destination = output_dir.join(path);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&destination, file.data())?;
    }
    for (path, link) in reader.symlinks() {
        let destination = output_dir.join(path);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        create_symlink(&destination, link)?;
    }
    Ok(())
}

pub fn repack_asar(
    packed_root: &Path,
    unpacked_root: &Path,
    unpacked_paths: &BTreeSet<PathBuf>,
    output_path: &Path,
) -> Result<()> {
    let mut packed_entries = Vec::new();
    for entry in WalkDir::new(packed_root)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry?;
        if entry.path() == packed_root || !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(packed_root)?.to_path_buf();
        packed_entries.push((relative, entry.path().to_path_buf()));
    }

    let mut json_root = JsonValue::Object(JsonMap::from_iter([(
        "files".to_string(),
        JsonValue::Object(JsonMap::new()),
    )]));
    let mut buffer = Vec::new();
    let mut offset = 0usize;

    for (relative, source_path) in packed_entries {
        let bytes = fs::read(&source_path)?;
        let executable = is_executable(&source_path)?;
        let file_json = JsonValue::Object(JsonMap::from_iter([
            ("size".to_string(), JsonValue::from(bytes.len())),
            ("offset".to_string(), JsonValue::from(offset.to_string())),
            ("executable".to_string(), JsonValue::from(executable)),
        ]));
        insert_asar_json_entry(&mut json_root, &relative, file_json)?;
        offset += bytes.len();
        buffer.extend_from_slice(&bytes);
    }

    for relative in unpacked_paths {
        let source_path = unpacked_root.join(relative);
        if !source_path.exists() {
            bail!(
                "expected unpacked file {} to exist while repacking {}",
                source_path.display(),
                output_path.display()
            );
        }
        let size = fs::metadata(&source_path)?.len() as usize;
        let executable = is_executable(&source_path)?;
        let file_json = JsonValue::Object(JsonMap::from_iter([
            ("size".to_string(), JsonValue::from(size)),
            ("unpacked".to_string(), JsonValue::from(true)),
            ("executable".to_string(), JsonValue::from(executable)),
        ]));
        insert_asar_json_entry(&mut json_root, relative, file_json)?;
    }

    let mut json = serde_json::to_vec(&json_root)?;
    let json_size = json.len() as u32;
    let aligned = json_size + (4 - (json_size % 4)) % 4;
    json.resize(aligned as usize, 0);

    let mut output = Vec::with_capacity(16 + json.len() + buffer.len());
    output.extend_from_slice(&4u32.to_le_bytes());
    output.extend_from_slice(&(aligned + 8).to_le_bytes());
    output.extend_from_slice(&(aligned + 4).to_le_bytes());
    output.extend_from_slice(&json_size.to_le_bytes());
    output.extend_from_slice(&json);
    output.extend_from_slice(&buffer);
    fs::write(output_path, output)?;
    Ok(())
}

fn insert_asar_json_entry(root: &mut JsonValue, relative: &Path, entry: JsonValue) -> Result<()> {
    let mut current = root
        .get_mut("files")
        .and_then(JsonValue::as_object_mut)
        .context("asar root missing files object")?;
    let components = relative
        .components()
        .map(|component| {
            component
                .as_os_str()
                .to_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("non-utf8 path inside asar: {}", relative.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut entry = Some(entry);
    for (index, component) in components.iter().enumerate() {
        if index + 1 == components.len() {
            current.insert(
                component.clone(),
                entry.take().context("missing asar entry payload")?,
            );
        } else {
            let value = current.entry(component.clone()).or_insert_with(|| {
                JsonValue::Object(JsonMap::from_iter([(
                    "files".to_string(),
                    JsonValue::Object(JsonMap::new()),
                )]))
            });
            current = value
                .get_mut("files")
                .and_then(JsonValue::as_object_mut)
                .context("invalid asar directory structure")?;
        }
    }
    Ok(())
}

pub fn collect_unpacked_asar_paths(asar_path: &Path) -> Result<BTreeSet<PathBuf>> {
    let bytes = fs::read(asar_path)?;
    let (header, _) = Header::read(&mut &bytes[..])?;
    let mut unpacked = BTreeSet::new();
    collect_unpacked_paths_recursive(&header, Path::new(""), &mut unpacked);
    Ok(unpacked)
}

fn collect_unpacked_paths_recursive(
    header: &Header,
    prefix: &Path,
    unpacked: &mut BTreeSet<PathBuf>,
) {
    match header {
        Header::Directory { files } => {
            for (name, child) in files {
                collect_unpacked_paths_recursive(child, &prefix.join(name), unpacked);
            }
        }
        Header::File(file) => {
            if file.unpacked() {
                unpacked.insert(prefix.to_path_buf());
            }
        }
        Header::Link { .. } => {}
    }
}

pub fn collect_repacked_unpacked_paths(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry.path().strip_prefix(root)?.to_path_buf();
        let extension = entry
            .path()
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        if matches!(extension, "node" | "so" | "dylib") {
            paths.insert(relative);
        }
    }
    Ok(paths)
}

pub fn materialize_unpacked_files(
    packed_root: &Path,
    unpacked_root: &Path,
    unpacked_paths: &BTreeSet<PathBuf>,
) -> Result<()> {
    for relative in unpacked_paths {
        let source = packed_root.join(relative);
        let destination = unpacked_root.join(relative);
        copy_path(&source, &destination)?;
    }
    Ok(())
}
