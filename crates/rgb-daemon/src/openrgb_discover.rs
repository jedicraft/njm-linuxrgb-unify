use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Inputs for OpenRGB binary / AppImage resolution. Tests inject temp dirs here.
#[derive(Debug, Clone)]
pub struct ResolveContext {
    pub env_bin: Option<PathBuf>,
    pub config_bin: Option<PathBuf>,
    pub config_appimage: Option<PathBuf>,
    pub path_var: String,
    pub home: PathBuf,
    pub home_scan_root: PathBuf,
    pub system_bins: Vec<PathBuf>,
    pub opt_dir: PathBuf,
}

impl ResolveContext {
    pub fn from_process(config_bin: Option<PathBuf>, config_appimage: Option<PathBuf>) -> Self {
        Self {
            env_bin: std::env::var_os("RGB_MASTER_OPENRGB_BIN").map(PathBuf::from),
            config_bin,
            config_appimage,
            path_var: std::env::var("PATH").unwrap_or_default(),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/root")),
            home_scan_root: PathBuf::from("/home"),
            system_bins: vec![
                PathBuf::from("/usr/bin/openrgb"),
                PathBuf::from("/usr/local/bin/openrgb"),
                PathBuf::from("/opt/openrgb/openrgb"),
            ],
            opt_dir: PathBuf::from("/opt"),
        }
    }
}

/// Resolve the OpenRGB executable to launch.
///
/// Priority: `RGB_MASTER_OPENRGB_BIN`, config `openrgb_bin`, config
/// `openrgb_appimage`, then auto-discovery (`PATH`, system paths, AppImages).
pub fn resolve_openrgb(ctx: &ResolveContext) -> anyhow::Result<PathBuf> {
    if let Some(path) = ctx.env_bin.as_ref() {
        return accept_explicit(path, "RGB_MASTER_OPENRGB_BIN");
    }
    if let Some(path) = ctx.config_bin.as_ref() {
        return accept_explicit(path, "openrgb_bin");
    }
    if let Some(path) = ctx.config_appimage.as_ref() {
        return accept_explicit(path, "openrgb_appimage");
    }
    discover_openrgb(ctx)
}

pub fn discover_openrgb(ctx: &ResolveContext) -> anyhow::Result<PathBuf> {
    if let Some(path) = find_on_path(&ctx.path_var, "openrgb") {
        return Ok(path);
    }
    for candidate in &ctx.system_bins {
        if is_usable_executable(candidate) {
            return Ok(candidate.clone());
        }
    }
    if let Some(path) = newest_appimage(ctx) {
        return Ok(path);
    }
    anyhow::bail!("OpenRGB was not found on PATH, in system locations, or as an AppImage")
}

fn accept_explicit(path: &Path, source: &str) -> anyhow::Result<PathBuf> {
    if is_ephemeral_mount(path) {
        anyhow::bail!(
            "refusing to launch OpenRGB from temporary mount {} ({source})",
            path.display()
        );
    }
    if !path.exists() {
        anyhow::bail!("OpenRGB path from {source} not found: {}", path.display());
    }
    Ok(path.to_path_buf())
}

fn find_on_path(path_var: &str, name: &str) -> Option<PathBuf> {
    for dir in path_var.split(':').filter(|part| !part.is_empty()) {
        let candidate = Path::new(dir).join(name);
        if is_usable_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn newest_appimage(ctx: &ResolveContext) -> Option<PathBuf> {
    let mut matches = Vec::new();
    collect_appimages(&ctx.home.join("Applications"), &mut matches);
    collect_appimages(&ctx.opt_dir, &mut matches);
    if is_root_home(&ctx.home) {
        if let Ok(entries) = fs::read_dir(&ctx.home_scan_root) {
            for entry in entries.flatten() {
                collect_appimages(&entry.path().join("Applications"), &mut matches);
            }
        }
    }
    matches
        .into_iter()
        .max_by_key(|(_, mtime)| *mtime)
        .map(|(path, _)| path)
}

fn collect_appimages(dir: &Path, out: &mut Vec<(PathBuf, SystemTime)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !(name.starts_with("OpenRGB") && name.ends_with(".AppImage")) {
            continue;
        }
        if !is_usable_executable(&path) {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        out.push((path, mtime));
    }
}

pub fn is_ephemeral_mount(path: &Path) -> bool {
    path.to_string_lossy().contains("/tmp/.mount_OpenRG")
}

fn is_root_home(home: &Path) -> bool {
    home == Path::new("/root")
}

fn is_usable_executable(path: &Path) -> bool {
    if is_ephemeral_mount(path) {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    // NTFS and other mounts that ignore Unix mode bits often present every
    // file as executable or as 0777. Treat a readable regular file as usable
    // when the execute bit cannot be trusted; still skip empty placeholders.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        mode & 0o111 != 0 || meta.len() > 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
