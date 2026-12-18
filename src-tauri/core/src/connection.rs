//! Saving a connection: which service, which model, which key. Port of
//! `saveConfig` in `app/providers.js`. A key is only ever stored for, and
//! sent to, the service it belongs to.

use crate::providers::{find, normalize_base_url};
use regex::Regex;
use serde_json::{Map, Value};

/// The connection that uses a ChatGPT plan through OpenAI's Codex program.
pub const CHATGPT: &str = "chatgpt";

pub struct Prefs<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub key: &'a str,
    pub base_url: Option<&'a str>,
    pub remove: bool,
}

/// What to change in the key store alongside the new settings.
#[derive(Debug, PartialEq)]
pub enum KeyChange {
    Keep,
    Store { slot: String, secret: String },
    Remove { slot: String },
}

pub fn valid_model(id: &str, model: &str) -> bool {
    if id == "custom" {
        return !model.trim().is_empty()
            && model.chars().count() <= 256
            && !model.chars().any(char::is_control);
    }
    Regex::new(r"^[~a-zA-Z0-9._:/-]{1,160}$")
        .unwrap()
        .is_match(model)
}

/// `env_active` says whether an environment variable already provides this
/// service's key.
pub fn save(
    config: &Map<String, Value>,
    prefs: &Prefs,
    env_active: bool,
) -> Result<(Map<String, Value>, KeyChange), String> {
    let id = prefs.provider;
    // ChatGPT signs in through Codex and keeps no key here.
    let provider = find(id);
    if provider.is_none() && id != CHATGPT {
        return Err("Unknown connection.".into());
    }
    if !valid_model(id, prefs.model) {
        return Err("Choose a model first.".into());
    }
    let custom_root = if id == "custom" {
        Some(normalize_base_url(prefs.base_url.unwrap_or(""))?)
    } else {
        None
    };
    let current = config.get("provider").and_then(Value::as_str);
    let current_root = config.get("customBaseUrl").and_then(Value::as_str);
    let changed = current.is_some()
        && (Some(id) != current || (id == "custom" && custom_root.as_deref() != current_root));
    let mut next = config.clone();
    next.insert("provider".into(), id.into());
    let mut models = config
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    models.insert(id.into(), prefs.model.into());
    next.insert("models".into(), Value::Object(models));
    next.insert("onboarded".into(), true.into());
    // A new connection never inherits “never ask”.
    if changed && next.get("reviewMode").and_then(Value::as_str) == Some("never") {
        next.insert("reviewMode".into(), "matters".into());
    }
    if changed {
        next.insert("shareControls".into(), false.into());
    }
    let Some(provider) = provider else {
        return Ok((next, KeyChange::Keep));
    };
    let slot = provider.slot.to_string();
    let mut change = KeyChange::Keep;
    if let Some(root) = custom_root {
        if current_root != Some(root.as_str()) {
            // A saved key belongs to one address and is never sent to another.
            next.remove(&slot);
            change = KeyChange::Remove { slot: slot.clone() };
            if current_root.is_some() {
                next.insert("autoListen".into(), false.into());
            }
        }
        next.insert("customBaseUrl".into(), root.into());
    }
    if prefs.remove {
        next.remove(&slot);
        change = KeyChange::Remove { slot: slot.clone() };
    }
    let key = prefs.key.trim();
    if !key.is_empty() {
        if env_active {
            return Err("The environment key is active.".into());
        }
        check_key_matches(id, key)?;
        let secret = if id == "custom" {
            format!("{}\n{}", next["customBaseUrl"].as_str().unwrap_or(""), key)
        } else {
            key.to_string()
        };
        // The settings file only records that a key exists. The key itself
        // lives in the macOS Keychain.
        next.insert(slot.clone(), "keychain".into());
        change = KeyChange::Store { slot, secret };
    } else if id != "custom" && !env_active && !next.contains_key(&slot) {
        return Err(format!("Enter your {} API key.", provider.label));
    }
    Ok((next, change))
}

/// Catch a key pasted into the wrong service before it is sent anywhere.
pub fn check_key_matches(id: &str, key: &str) -> Result<(), String> {
    let starts = |p: &str| key.starts_with(p);
    if id != "trustedrouter" && id != "custom" && starts("sk-tr-v1-") {
        return Err("Choose TrustedRouter for this key.".into());
    }
    if id != "vercel" && id != "custom" && Regex::new(r"^vck[_-]").unwrap().is_match(key) {
        return Err("Choose Vercel AI Gateway for this key.".into());
    }
    if id == "vercel" && Regex::new(r"^(sk-|AIza|AQ\.|vcp_)").unwrap().is_match(key) {
        return Err("Use a Vercel AI Gateway API key.".into());
    }
    if ["openai", "deepseek", "trustedrouter"].contains(&id) && starts("sk-or-") {
        return Err("Choose OpenRouter for this key.".into());
    }
    if ["deepseek", "trustedrouter"].contains(&id) && starts("sk-proj-") {
        return Err("Choose OpenAI for this key.".into());
    }
    if id == "openrouter" && !starts("sk-or-") {
        return Err("Use an OpenRouter key beginning with sk-or-.".into());
    }
    if id == "google" && starts("sk-") {
        return Err("Use a Gemini API key from Google AI Studio.".into());
    }
    if ["openai", "deepseek", "trustedrouter"].contains(&id)
        && Regex::new(r"^(AIza|AQ\.)").unwrap().is_match(key)
    {
        return Err("Choose Google for this key.".into());
    }
    if key.contains(['\r', '\n']) {
        return Err("Paste the key on one line.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prefs<'a>(provider: &'a str, model: &'a str, key: &'a str) -> Prefs<'a> {
        Prefs {
            provider,
            model,
            key,
            base_url: None,
            remove: false,
        }
    }

    #[test]
    fn keys_go_to_their_own_service() {
        let config = Map::new();
        assert_eq!(
            save(&config, &prefs("openai", "gpt-x", "sk-or-1"), false).unwrap_err(),
            "Choose OpenRouter for this key."
        );
        assert_eq!(
            save(&config, &prefs("openrouter", "a/b", "sk-1"), false).unwrap_err(),
            "Use an OpenRouter key beginning with sk-or-."
        );
        assert_eq!(
            save(&config, &prefs("google", "g", "sk-1"), false).unwrap_err(),
            "Use a Gemini API key from Google AI Studio."
        );
        assert_eq!(
            save(&config, &prefs("openai", "gpt-x", ""), false).unwrap_err(),
            "Enter your OpenAI API key."
        );
        assert_eq!(
            save(&config, &prefs("openai", "gpt-x", "sk-1"), true).unwrap_err(),
            "The environment key is active."
        );
        assert!(save(&config, &prefs("openai", "bad model!", "sk-1"), false).is_err());
        let (next, change) = save(&config, &prefs("openai", "gpt-x", "sk-1"), false).unwrap();
        assert_eq!(next["secret"], json!("keychain"));
        assert_eq!(
            change,
            KeyChange::Store {
                slot: "secret".into(),
                secret: "sk-1".into()
            }
        );
    }

    #[test]
    fn switching_service_resets_never_ask() {
        let mut config = Map::new();
        config.insert("provider".into(), json!("openai"));
        config.insert("reviewMode".into(), json!("never"));
        config.insert("geminiSecret".into(), json!("keychain"));
        let (next, _) = save(&config, &prefs("google", "g", ""), false).unwrap();
        assert_eq!(next["reviewMode"], json!("matters"));
    }

    #[test]
    fn a_custom_key_is_bound_to_its_address() {
        let mut config = Map::new();
        config.insert("provider".into(), json!("custom"));
        config.insert("customBaseUrl".into(), json!("https://a.example.com/v1"));
        config.insert("customSecret".into(), json!("keychain"));
        let p = Prefs {
            provider: "custom",
            model: "m",
            key: "",
            base_url: Some("https://b.example.com/v1"),
            remove: false,
        };
        let (next, change) = save(&config, &p, false).unwrap();
        assert!(next.get("customSecret").is_none());
        assert_eq!(
            change,
            KeyChange::Remove {
                slot: "customSecret".into()
            }
        );
        let p = Prefs { key: "k", ..p };
        let (_, change) = save(&config, &p, false).unwrap();
        assert_eq!(
            change,
            KeyChange::Store {
                slot: "customSecret".into(),
                secret: "https://b.example.com/v1\nk".into()
            }
        );
    }

    #[test]
    fn chatgpt_needs_no_key_and_keeps_other_keys() {
        let mut config = Map::new();
        config.insert("provider".into(), "openai".into());
        config.insert("secret".into(), "keychain".into());
        let prefs = Prefs {
            provider: CHATGPT,
            model: "gpt-6.1-terra",
            key: "",
            base_url: None,
            remove: false,
        };
        let (next, change) = save(&config, &prefs, false).unwrap();
        assert_eq!(change, KeyChange::Keep);
        assert_eq!(next["provider"], "chatgpt");
        assert_eq!(next["models"]["chatgpt"], "gpt-6.1-terra");
        assert_eq!(next["secret"], "keychain");
        let bad = Prefs {
            model: "bad model",
            ..prefs
        };
        assert!(save(&config, &bad, false).is_err());
    }
}
