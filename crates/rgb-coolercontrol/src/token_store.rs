use crate::config::config_dir;
use crate::error::{CoolerControlError, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const ENV_TOKEN: &str = "RGB_MASTER_COOLERCONTROL_TOKEN";
const KEYRING_SERVICE: &str = "rgb-master";
const KEYRING_ACCOUNT: &str = "coolercontrol";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Environment,
    Keyring,
    File,
}

pub fn token_file_path() -> PathBuf {
    config_dir().join("coolercontrol.token")
}

pub fn load_token() -> Result<Option<(String, TokenSource)>> {
    if let Ok(token) = std::env::var(ENV_TOKEN) {
        let trimmed = token.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(Some((trimmed, TokenSource::Environment)));
        }
    }
    if let Some(token) = load_from_keyring()? {
        return Ok(Some((token, TokenSource::Keyring)));
    }
    if let Some(token) = load_from_file()? {
        return Ok(Some((token, TokenSource::File)));
    }
    Ok(None)
}

pub fn store_token(token: &str) -> Result<TokenSource> {
    if store_in_keyring(token).is_ok() {
        let _ = delete_file_token();
        return Ok(TokenSource::Keyring);
    }
    store_in_file(token)?;
    Ok(TokenSource::File)
}

pub fn clear_token() -> Result<()> {
    let _ = clear_keyring();
    delete_file_token()?;
    Ok(())
}

fn load_from_file() -> Result<Option<String>> {
    let path = token_file_path();
    if !path.exists() {
        return Ok(None);
    }
    let mode = std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path)?.permissions());
    if mode & 0o077 != 0 {
        return Err(CoolerControlError::msg(format!(
            "CoolerControl token file {} is readable by group or others",
            path.display()
        )));
    }
    let raw = fs::read_to_string(path)?;
    let token = raw.trim().to_string();
    if token.is_empty() {
        Ok(None)
    } else {
        Ok(Some(token))
    }
}

fn store_in_file(token: &str) -> Result<()> {
    let path = token_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    }
    let tmp = path.with_extension("token.tmp");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(token.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    fs::rename(&tmp, &path)?;
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(())
}

fn delete_file_token() -> Result<()> {
    let path = token_file_path();
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn secret_tool() -> Option<PathBuf> {
    if std::env::var_os("RGB_MASTER_DISABLE_KEYRING").is_some() {
        return None;
    }
    system_bin("secret-tool")
}

fn system_bin(name: &str) -> Option<PathBuf> {
    for dir in ["/usr/bin", "/bin"] {
        let candidate = PathBuf::from(dir).join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn load_from_keyring() -> Result<Option<String>> {
    let Some(tool) = secret_tool() else {
        return Ok(None);
    };
    let output = Command::new(tool)
        .args([
            "lookup",
            "service",
            KEYRING_SERVICE,
            "account",
            KEYRING_ACCOUNT,
        ])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if token.is_empty() {
                Ok(None)
            } else {
                Ok(Some(token))
            }
        }
        Ok(_) => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn store_in_keyring(token: &str) -> Result<()> {
    let Some(tool) = secret_tool() else {
        return Err(CoolerControlError::msg("Secret Service is unavailable"));
    };
    let mut child = Command::new(tool)
        .args([
            "store",
            "--label",
            "rgb-master CoolerControl token",
            "service",
            KEYRING_SERVICE,
            "account",
            KEYRING_ACCOUNT,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(stdin) = child.stdin.as_mut() {
        stdin.write_all(token.as_bytes())?;
    }
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(CoolerControlError::msg(
            "Secret Service refused to store the CoolerControl token",
        ))
    }
}

fn clear_keyring() -> Result<()> {
    let Some(tool) = secret_tool() else {
        return Ok(());
    };
    let _ = Command::new(tool)
        .args([
            "clear",
            "service",
            KEYRING_SERVICE,
            "account",
            KEYRING_ACCOUNT,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}
