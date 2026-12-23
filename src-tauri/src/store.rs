//! Settings on disk and keys in the macOS Keychain. Replaces `write()` in
//! `app/main.js` and Electron's `safeStorage` in `app/providers.js`.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;

const SERVICE: &str = "app.flash.desktop";

pub struct Store {
    path: PathBuf,
    pub config: Map<String, Value>,
    /// Provider keys taken from the environment at startup, by variable name.
    pub env: HashMap<String, String>,
}

impl Store {
    pub fn open(dir: PathBuf, env: HashMap<String, String>) -> Self {
        let path = dir.join("preferences.json");
        let config = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        Store { path, config, env }
    }

    /// Readable by this user only, like the Electron build.
    pub fn write(&mut self, next: Map<String, Value>) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| "Can't save settings.".to_string())?;
        }
        let text = serde_json::to_string(&next).map_err(|_| "Can't save settings.".to_string())?;
        let tmp = self.path.with_extension("json.new");
        write_private(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &self.path).map_err(|_| "Can't save settings.".to_string())?;
        self.config = next;
        Ok(())
    }

    pub fn str(&self, name: &str) -> Option<&str> {
        self.config.get(name).and_then(Value::as_str)
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.config.get(name).and_then(Value::as_bool)
    }
}

/// Replace a file at once, readable by this user only.
pub fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|_| "Can't save this.".to_string())?;
    }
    let tmp = path.with_extension("json.new");
    write_private(&tmp, bytes)?;
    std::fs::rename(&tmp, path).map_err(|_| "Can't save this.".to_string())
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Can't save settings.".to_string())?;
    file.write_all(bytes)
        .map_err(|_| "Can't save settings.".to_string())
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|_| "Can't save settings.".to_string())
}

/// Read provider settings once, then remove every `*_API_KEY` variable so
/// apps Flash opens don't inherit them. Runs before any other thread starts.
pub fn take_provider_environment() -> HashMap<String, String> {
    let wanted = [
        "OPENAI_API_KEY",
        "GEMINI_API_KEY",
        "AI_GATEWAY_API_KEY",
        "DEEPSEEK_API_KEY",
        "OPENSKY_CUSTOM_API_KEY",
        "OPENROUTER_API_KEY",
        "TRUSTEDROUTER_API_KEY",
        "OPENSKY_CUSTOM_BASE_URL",
        "OPENSKY_MODEL",
    ];
    let mut taken = HashMap::new();
    for (name, value) in std::env::vars() {
        if wanted.contains(&name.as_str()) {
            taken.insert(name.clone(), value);
        }
        if name.to_uppercase().ends_with("_API_KEY") {
            std::env::remove_var(&name);
        }
    }
    taken
}

#[cfg(target_os = "macos")]
pub mod keychain {
    use super::SERVICE;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    pub fn get(slot: &str) -> Option<String> {
        get_generic_password(SERVICE, slot)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    }
    pub fn set(slot: &str, secret: &str) -> Result<(), String> {
        set_generic_password(SERVICE, slot, secret.as_bytes())
            .map_err(|_| "Unlock the Keychain to save this key.".to_string())
    }
    pub fn remove(slot: &str) {
        let _ = delete_generic_password(SERVICE, slot);
    }
}

#[cfg(not(target_os = "macos"))]
pub mod keychain {
    pub fn get(_: &str) -> Option<String> {
        None
    }
    pub fn set(_: &str, _: &str) -> Result<(), String> {
        Err(
            "Saving keys on this system isn't in the Rust build yet. Use an environment variable."
                .into(),
        )
    }
    pub fn remove(_: &str) {}
}
