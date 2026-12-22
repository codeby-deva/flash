//! Settings apply one at a time. Each has its own check, so a window can't
//! store anything else. Port of `app/options.js`.

use serde_json::{Map, Value};

/// The language people speak and type, until they choose another in Settings.
pub const DEFAULT_LANGUAGE: &str = "en";

fn language_code(value: &str) -> bool {
    value == "auto"
        || regex::Regex::new(r"^[a-z]{2,3}(?:-[A-Z][a-z]{3})?(?:-[A-Z]{2})?$")
            .unwrap()
            .is_match(value)
}

fn allowed(name: &str, value: &Value) -> bool {
    let flag = value.is_boolean();
    let text = value.as_str();
    match name {
        "voice" | "autoListen" | "voiceOnline" | "localVoice" | "slow" | "shareControls"
        | "automaticUpdates" => flag,
        "reviewMode" => matches!(text, Some("matters" | "all" | "never")),
        "speed" => matches!(text, Some("" | "priority" | "ultrafast")),
        "pointerMode" => matches!(text, Some("sensitive" | "standard" | "controller")),
        "language" => text.is_some_and(language_code),
        "preferences" => text.is_some_and(|t| t.encode_utf16().count() <= 3000),
        "show" => matches!(text, Some("bar" | "dock" | "both")),
        "callName" => text.is_some_and(|t| t.is_empty() || crate::commands::valid_name(t)),
        "setupStep" => text.is_some_and(|t| {
            (1..=20).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_lowercase())
        }),
        _ => false,
    }
}

pub fn set_option(
    config: &Map<String, Value>,
    name: &str,
    value: Value,
) -> Result<Map<String, Value>, String> {
    if !allowed(name, &value) {
        return Err(if name == "callName" {
            "Use up to 24 letters, numbers, spaces or hyphens, starting with a letter."
        } else {
            "That setting couldn’t be changed."
        }
        .into());
    }
    let mut next = config.clone();
    next.insert(name.to_string(), value);
    // This is their own choice now, so an update leaves it alone.
    if name == "reviewMode" {
        next.insert("asksLess".into(), Value::Bool(true));
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_known_settings_with_valid_values() {
        let config = Map::new();
        assert!(set_option(&config, "voice", json!(true)).is_ok());
        assert!(set_option(&config, "voice", json!("yes")).is_err());
        assert!(set_option(&config, "secret", json!("sk-1")).is_err());
        assert!(set_option(&config, "language", json!("zh-Hant")).is_ok());
        assert!(set_option(&config, "language", json!("../x")).is_err());
        assert!(set_option(&config, "setupStep", json!("Access")).is_err());
        let next = set_option(&config, "reviewMode", json!("all")).unwrap();
        assert_eq!(next["asksLess"], json!(true));
    }
}
