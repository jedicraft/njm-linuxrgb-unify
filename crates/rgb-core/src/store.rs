use crate::error::{CoreError, Result};
use crate::profile::Profile;
use std::fs;
use std::path::{Path, PathBuf};

/// Loads and saves unified profiles as TOML or JSON.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    root: PathBuf,
}

impl ProfileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        Ok(())
    }

    pub fn path_for(&self, name: &str) -> PathBuf {
        let toml = self.root.join(format!("{name}.toml"));
        if toml.exists() {
            return toml;
        }
        let json = self.root.join(format!("{name}.json"));
        if json.exists() {
            return json;
        }
        toml
    }

    pub fn load(&self, name: &str) -> Result<Profile> {
        let path = self.path_for(name);
        if !path.exists() {
            return Err(CoreError::ProfileNotFound(name.to_string()));
        }
        load_profile_file(&path)
    }

    pub fn save(&self, profile: &Profile) -> Result<PathBuf> {
        self.ensure_dir()?;
        profile.validate()?;
        let path = self.root.join(format!("{}.toml", profile.name));
        save_profile_file(&path, profile)?;
        Ok(path)
    }

    pub fn list(&self) -> Result<Vec<String>> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = entry.path();
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext == "toml" || ext == "json" {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        names.push(stem.to_string());
                    }
                }
            }
        }
        names.sort();
        names.dedup();
        Ok(names)
    }
}

pub fn load_profile_file(path: &Path) -> Result<Profile> {
    let raw = fs::read_to_string(path)?;
    let profile = match path.extension().and_then(|e| e.to_str()) {
        Some("json") => serde_json::from_str(&raw)?,
        _ => toml::from_str(&raw)?,
    };
    Profile::validate(&profile)?;
    Ok(profile)
}

pub fn save_profile_file(path: &Path, profile: &Profile) -> Result<()> {
    profile.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let encoded = match path.extension().and_then(|e| e.to_str()) {
        Some("json") => serde_json::to_string_pretty(profile)?,
        _ => toml::to_string_pretty(profile)?,
    };
    atomic_write(path, encoded.as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("toml")
    ));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}
