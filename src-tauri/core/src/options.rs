//! Settings apply one at a time. Each has its own check, so a window can't
//! store anything else. Port of `app/options.js`.

use serde_json::{Map, Value};

/// The language people speak and type, until they choose another in Settings.
/// Automatic listens for English and Spanish.
pub const DEFAULT_LANGUAGE: &str = "auto";

fn language_code(value: &str) -> bool {
    value == "auto"
        || regex::Regex::new(r"^[a-z]{2,3}(?:-[A-Z][a-z]{3})?(?:-[A-Z]{2})?$")
            .unwrap()
            .is_match(value)
}

fn short(value: &Value, most: usize) -> bool {
    value
        .as_str()
        .is_some_and(|t| !t.trim().is_empty() && t.chars().count() <= most)
}

/// macOS names every app like com.apple.Notes.
fn bundle_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A list of apps as it's saved: their bundle ids and names.
pub fn apps(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|app| {
            let id = app["id"].as_str().filter(|id| bundle_id(id))?;
            let name = app["name"].as_str().filter(|_| short(&app["name"], 100))?;
            Some((id.to_string(), name.to_string()))
        })
        .collect()
}

fn allowed(name: &str, value: &Value) -> bool {
    let flag = value.is_boolean();
    let text = value.as_str();
    match name {
        "voice" | "autoListen" | "voiceOnline" | "localVoice" | "slow" | "shareControls"
        | "automaticUpdates" | "background" | "onlyApp" | "practice" | "speak" | "history" => flag,
        "uiLanguage" => matches!(text, Some("auto" | "en" | "es")),
        // At most 30 apps, each with its bundle id and name.
        "privateApps" => value
            .as_array()
            .is_some_and(|l| l.len() <= 30 && apps(Some(value)).len() == l.len()),
        "appNotes" => value.as_object().is_some_and(|notes| {
            notes.len() <= 30
                && notes.iter().all(|(id, note)| {
                    bundle_id(id) && short(&note["name"], 100) && short(&note["text"], 500)
                })
        }),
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

/// Whether the AI gets the page's text and names with each picture. On, unless
/// the person turned it off. An older version saved “off” by itself whenever
/// the AI changed, so only a choice made in Settings counts.
pub fn shares(config: &Map<String, Value>) -> bool {
    let is = |name: &str, on: bool| config.get(name) == Some(&Value::Bool(on));
    !(is("shareChosen", true) && is("shareControls", false))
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
    if name == "shareControls" {
        next.insert("shareChosen".into(), Value::Bool(true));
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_page_is_shared_until_someone_turns_it_off() {
        let mut config = Map::new();
        assert!(shares(&config));
        // Saved by an older version when the AI changed, not by the person.
        config.insert("shareControls".into(), json!(false));
        assert!(shares(&config));
        let off = set_option(&config, "shareControls", json!(false)).unwrap();
        assert!(!shares(&off));
        let on = set_option(&off, "shareControls", json!(true)).unwrap();
        assert!(shares(&on));
        // A window can't set the mark by itself.
        assert!(set_option(&config, "shareChosen", json!(false)).is_err());
    }

    #[test]
    fn only_known_settings_with_valid_values() {
        let config = Map::new();
        assert!(set_option(&config, "voice", json!(true)).is_ok());
        assert!(set_option(&config, "voice", json!("yes")).is_err());
        assert!(set_option(&config, "secret", json!("sk-1")).is_err());
        assert!(set_option(&config, "language", json!("zh-Hant")).is_ok());
        assert!(set_option(&config, "language", json!("../x")).is_err());
        assert!(set_option(&config, "setupStep", json!("Access")).is_err());
        assert!(set_option(&config, "background", json!(false)).is_ok());
        assert!(set_option(&config, "uiLanguage", json!("es")).is_ok());
        assert!(set_option(&config, "uiLanguage", json!("fr")).is_err());
        let private = json!([{ "id": "com.apple.Passwords", "name": "Passwords" }]);
        assert!(set_option(&config, "privateApps", private.clone()).is_ok());
        assert_eq!(apps(Some(&private)).len(), 1);
        assert!(set_option(
            &config,
            "privateApps",
            json!([{ "id": "../x y", "name": "X" }])
        )
        .is_err());
        assert!(set_option(
            &config,
            "appNotes",
            json!({ "com.apple.mail": { "name": "Mail", "text": "Sign as Ana." } })
        )
        .is_ok());
        assert!(set_option(
            &config,
            "appNotes",
            json!({ "com.apple.mail": { "name": "Mail", "text": "x".repeat(501) } })
        )
        .is_err());
        let next = set_option(&config, "reviewMode", json!("all")).unwrap();
        assert_eq!(next["asksLess"], json!(true));
    }
}
