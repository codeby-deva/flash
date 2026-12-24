//! Built-in commands and the one desktop tool a model may call.
//! Port of `app/commands.js` and `app/shortcuts.js`. Every step a model sends
//! goes through `validate` before anything reaches the desktop.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;

pub const MAX_STEPS: usize = 8;

pub const ACTIONS: [&str; 14] = [
    "open",
    "move",
    "click",
    "double_click",
    "right_click",
    "scroll",
    "press",
    "type",
    "label",
    "box",
    "line",
    "copy_region",
    "record",
    "wait",
];

pub const FOLDERS: [&str; 5] = ["desktop", "downloads", "documents", "pictures", "videos"];

/// Program name → (macOS app name, Windows target).
pub const PROGRAMS: [(&str, &str, &str); 15] = [
    ("calendar", "Calendar", "outlookcal:"),
    ("mail", "Mail", "mailto:"),
    ("calculator", "Calculator", "calc.exe"),
    ("notes", "Notes", "notepad.exe"),
    ("files", "Finder", "explorer.exe"),
    ("browser", "Safari", "https://www.google.com"),
    ("settings", "System Settings", "ms-settings:"),
    ("music", "Music", "spotify:"),
    ("camera", "Photo Booth", "microsoft.windows.camera:"),
    ("spotify", "Spotify", "spotify:"),
    ("chrome", "Google Chrome", "chrome.exe"),
    ("slack", "Slack", "slack:"),
    ("claude", "Claude", "claude:"),
    ("textedit", "TextEdit", "notepad.exe"),
    ("notepad", "TextEdit", "notepad.exe"),
];

/// Websites people ask for by name.
const SITES: [(&str, &str); 24] = [
    ("youtube", "youtube.com"),
    ("google", "google.com"),
    ("gmail", "mail.google.com"),
    ("google drive", "drive.google.com"),
    ("google docs", "docs.google.com"),
    ("google maps", "maps.google.com"),
    ("google calendar", "calendar.google.com"),
    ("discord", "discord.com"),
    ("github", "github.com"),
    ("reddit", "reddit.com"),
    ("twitter", "x.com"),
    ("instagram", "instagram.com"),
    ("facebook", "facebook.com"),
    ("whatsapp", "web.whatsapp.com"),
    ("linkedin", "linkedin.com"),
    ("tiktok", "tiktok.com"),
    ("twitch", "twitch.tv"),
    ("netflix", "netflix.com"),
    ("amazon", "amazon.com"),
    ("wikipedia", "wikipedia.org"),
    ("chatgpt", "chatgpt.com"),
    ("claude", "claude.ai"),
    ("notion", "notion.so"),
    ("figma", "figma.com"),
];

/// Endings of a spoken or typed address. Others could be a file, such as
/// notes.md or report.zip.
const ENDINGS: [&str; 17] = [
    "com", "org", "net", "io", "ai", "dev", "co", "gov", "edu", "tv", "me", "app", "es", "uk",
    "de", "fr", "eu",
];

const ALIASES: [(&str, &str); 20] = [
    ("claude code", "claude"),
    ("claude desktop", "claude"),
    // What speech recognition often makes of it.
    ("cloud code", "claude"),
    ("claud code", "claude"),
    ("safari", "browser"),
    ("web browser", "browser"),
    ("default browser", "browser"),
    ("google chrome", "chrome"),
    ("microsoft edge", "edge"),
    ("microsoft word", "word"),
    ("microsoft excel", "excel"),
    ("microsoft teams", "teams"),
    ("visual studio code", "vscode"),
    ("vs code", "vscode"),
    ("finder", "files"),
    ("file explorer", "files"),
    ("system settings", "settings"),
    ("system preferences", "settings"),
    ("photo booth", "camera"),
    ("apple music", "music"),
];

const KEY_ALIASES: [(&str, &str); 52] = [
    ("control", "ctrl"),
    ("ctl", "ctrl"),
    ("cmd", "primary"),
    ("command", "primary"),
    ("win", "meta"),
    ("windows", "meta"),
    ("super", "meta"),
    ("os", "meta"),
    ("gui", "meta"),
    ("option", "alt"),
    ("opt", "alt"),
    ("return", "enter"),
    ("cr", "enter"),
    ("esc", "escape"),
    ("del", "delete"),
    ("bs", "backspace"),
    ("spacebar", "space"),
    ("space bar", "space"),
    ("arrowup", "up"),
    ("arrow_up", "up"),
    ("arrow up", "up"),
    ("arrowdown", "down"),
    ("arrow_down", "down"),
    ("arrow down", "down"),
    ("arrowleft", "left"),
    ("arrow_left", "left"),
    ("arrow left", "left"),
    ("arrowright", "right"),
    ("arrow_right", "right"),
    ("arrow right", "right"),
    ("pgup", "pageup"),
    ("page_up", "pageup"),
    ("page up", "pageup"),
    ("prior", "pageup"),
    ("pgdn", "pagedown"),
    ("page_down", "pagedown"),
    ("page down", "pagedown"),
    ("next", "pagedown"),
    ("equal", "="),
    ("equals", "="),
    ("minus", "-"),
    ("dash", "-"),
    ("hyphen", "-"),
    ("comma", ","),
    ("period", "."),
    ("dot", "."),
    ("slash", "/"),
    ("forwardslash", "/"),
    ("bracketleft", "["),
    ("leftbracket", "["),
    ("bracketright", "]"),
    ("rightbracket", "]"),
];

/// One desktop action. Positions and sizes use 0–1000 on each axis.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Step {
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub w: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// The words on the control a click is for. Flash looks it up itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Step {
    pub fn new(action: &str) -> Self {
        Step {
            action: action.to_string(),
            ..Default::default()
        }
    }
    pub fn with_text(action: &str, text: &str) -> Self {
        Step {
            text: Some(text.to_string()),
            ..Step::new(action)
        }
    }
    pub fn is_click(&self) -> bool {
        self.action.contains("click")
    }
    pub fn text(&self) -> &str {
        self.text.as_deref().unwrap_or("")
    }
}

/// A field a model filled with the wrong type. It is rejected when the action
/// uses the field, like `Number.isFinite` and `typeof` in the original.
const WRONG: f64 = f64::NAN;

fn number(value: &Value, key: &str) -> Option<f64> {
    match value.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_f64(),
        Some(_) => Some(WRONG),
    }
}

/// Read steps exactly as a model sent them. Nothing is trusted until `validate`.
pub fn parse_steps(value: &Value) -> Result<Vec<Step>, String> {
    let list = value
        .as_array()
        .ok_or_else(|| format!("Expected 1–{MAX_STEPS} actions"))?;
    list.iter()
        .map(|item| {
            let action = item
                .get("action")
                .and_then(Value::as_str)
                .ok_or("Unsupported action")?;
            let text = match item.get("text") {
                Some(Value::String(s)) => Some(s.clone()),
                // A non-string text is rejected wherever text is required.
                Some(Value::Null) | None => None,
                Some(_) => None,
            };
            Ok(Step {
                action: action.to_string(),
                x: number(item, "x"),
                y: number(item, "y"),
                w: number(item, "w"),
                h: number(item, "h"),
                text,
                dy: number(item, "dy"),
                seconds: number(item, "seconds"),
                effect: item
                    .get("effect")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                name: item.get("name").and_then(Value::as_str).map(str::to_string),
            })
        })
        .collect()
}

fn app_names() -> Vec<&'static str> {
    PROGRAMS
        .iter()
        .map(|(name, _, _)| *name)
        .chain(FOLDERS.iter().copied())
        .collect()
}

/// "Chrome", "Google Chrome.app" and "Safari" mean listed programs.
pub fn app_name(text: &str) -> String {
    let collapsed = text.trim().to_lowercase();
    let collapsed = whitespace().replace_all(&collapsed, " ");
    let name = collapsed
        .strip_suffix(".app")
        .unwrap_or(&collapsed)
        .to_string();
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, target)| target.to_string())
        .unwrap_or(name)
}

pub fn program(name: &str) -> Option<(&'static str, &'static str)> {
    PROGRAMS
        .iter()
        .find(|(id, _, _)| *id == name)
        .map(|(_, mac, other)| (*mac, *other))
}

/// The address of a well-known website, by its name.
pub fn named_site(name: &str) -> Option<String> {
    SITES
        .iter()
        .find(|(id, _)| *id == name)
        .map(|(_, host)| format!("https://{host}"))
}

/// A website as an https address: only its name, such as youtube.com. Pages,
/// searches, sign-ins, ports, numbers and names on a home or office network
/// are refused, so opening one can't carry anything along.
pub fn site(text: &str) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let host = R.get_or_init(|| {
        Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]{0,40}[a-z0-9])?\.){1,3}[a-z]{2,24}$").unwrap()
    });
    const PRIVATE: [&str; 9] = [
        "local",
        "localhost",
        "internal",
        "intranet",
        "lan",
        "home",
        "corp",
        "private",
        "test",
    ];
    let text = text.trim().to_lowercase();
    let name = text.strip_prefix("https://").unwrap_or(&text);
    let name = name.strip_suffix('/').unwrap_or(name);
    let ending = name.rsplit('.').next().unwrap_or("");
    (name.len() <= 64 && host.is_match(name) && !PRIVATE.contains(&ending))
        .then(|| format!("https://{name}"))
}

/// A listed app, folder or website, by any of its names.
pub fn known(text: &str) -> bool {
    openable(text, &[]).is_some()
}

/// What `open` may open: a listed app or folder, a website, or one of `apps`.
fn openable(text: &str, apps: &[String]) -> Option<String> {
    let name = app_name(text);
    if app_names().contains(&name.as_str()) {
        return Some(name);
    }
    crate::names::installed(text, apps)
        .cloned()
        .or_else(|| named_site(&name))
        .or_else(|| site(text))
}

fn whitespace() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn chord_only() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:(?:primary|ctrl|alt|shift|meta)\s*\+\s*){0,4}(?:[a-z0-9,./=\[\]-]|space|enter|tab|escape|backspace|delete|home|end|left|right|up|down|pageup|pagedown)$",
        )
        .unwrap()
    })
}

pub fn is_chord(text: &str) -> bool {
    chord_only().is_match(text)
}

/// Empty components stay, so "+delete" and "ctrl++a" are rejected rather than
/// silently dropped.
pub fn normalize_shortcut(value: &str) -> String {
    static PLUS: OnceLock<Regex> = OnceLock::new();
    let plus = PLUS.get_or_init(|| Regex::new(r"\s*\+\s*").unwrap());
    let lower = value.to_lowercase();
    let collapsed = whitespace().replace_all(&lower, " ");
    let joined = plus.replace_all(collapsed.trim(), "+");
    joined
        .split('+')
        .map(|part| {
            KEY_ALIASES
                .iter()
                .find(|(alias, _)| *alias == part)
                .map(|(_, key)| *key)
                .unwrap_or(part)
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn finite_in_range(n: Option<f64>) -> bool {
    matches!(n, Some(v) if v.is_finite() && (0.0..=1000.0).contains(&v))
}

fn integer(n: Option<f64>) -> Option<i64> {
    match n {
        Some(v) if v.is_finite() && v.fract() == 0.0 => Some(v as i64),
        _ => None,
    }
}

/// Check a whole batch before the first action. Normalizes app names and
/// shortcuts in place.
pub fn validate(steps: &mut [Step]) -> Result<(), String> {
    validate_with(steps, &[])
}

/// The same, when the request names installed `apps` that may be opened too.
pub fn validate_with(steps: &mut [Step], apps: &[String]) -> Result<(), String> {
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err(format!("Expected 1–{MAX_STEPS} actions"));
    }
    for s in steps.iter_mut() {
        if !ACTIONS.contains(&s.action.as_str()) {
            return Err("Unsupported action".into());
        }
        let a = s.action.as_str();
        if ["open", "type", "press", "label"].contains(&a) {
            match &s.text {
                Some(t) if !t.is_empty() && t.encode_utf16().count() <= 5000 => {}
                _ => return Err("Invalid text".into()),
            }
        }
        if a == "open" {
            s.text = Some(openable(s.text(), apps).ok_or("Unsupported app")?);
        }
        if a == "press" {
            let chord = normalize_shortcut(s.text());
            if !is_chord(&chord) {
                return Err("Unsupported shortcut".into());
            }
            s.text = Some(chord);
        }
        // Models fill in fields an action doesn't use, such as x for a key.
        if ["open", "type", "press", "record", "wait"].contains(&s.action.as_str()) {
            s.x = None;
            s.y = None;
        }
        // Only a click has a name to look for. Empty ones are left out by some
        // models and sent as "" by others.
        s.name = s
            .name
            .take()
            .filter(|_| s.action.contains("click"))
            .map(|n| crate::controls::plain(&n))
            .filter(|n| !n.is_empty());
        let a = s.action.as_str();
        if a == "scroll" && !matches!(integer(s.dy), Some(dy) if dy.abs() <= 3000) {
            return Err("Invalid scroll amount".into());
        }
        if a == "record" && !matches!(integer(s.seconds), Some(n) if (1..=15).contains(&n)) {
            return Err("Record 1–15 seconds".into());
        }
        if (["move", "label", "line", "box", "copy_region"].contains(&a)
            || s.x.is_some()
            || s.y.is_some())
            && !(finite_in_range(s.x) && finite_in_range(s.y))
        {
            return Err("Invalid position".into());
        }
        if ["box", "line", "copy_region"].contains(&a) {
            let sized = matches!(s.w, Some(w) if w.is_finite() && w > 0.0)
                && matches!(s.h, Some(h) if h.is_finite() && h > 0.0);
            if !sized
                || s.x.unwrap_or(0.0) + s.w.unwrap_or(0.0) > 1000.0
                || s.y.unwrap_or(0.0) + s.h.unwrap_or(0.0) > 1000.0
            {
                return Err("Invalid region".into());
            }
        }
    }
    Ok(())
}

pub fn without_command_prefix(input: &str) -> String {
    static R: OnceLock<[Regex; 3]> = OnceLock::new();
    let [a, b, c] = R.get_or_init(|| {
        [
            Regex::new(r"(?i)^(?:(?:hey|hi|okay|ok),?\s+(?:flash,?\s+)?|flash,?\s+)").unwrap(),
            Regex::new(r"(?i)^(?:please,?\s+)?(?:can|could)\s+you\s+").unwrap(),
            Regex::new(r"(?i)^please,?\s+").unwrap(),
        ]
    });
    let t = a.replace(input, "");
    let t = b.replace(&t, "");
    c.replace(&t, "").into_owned()
}

/// What Flash answers to when it isn't "Flash": 1 to 24 letters, digits,
/// spaces, hyphens or apostrophes, starting with a letter.
pub fn valid_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=24).contains(&count)
        && name == name.trim()
        && name.chars().next().is_some_and(char::is_alphabetic)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '’'))
}

/// Take the name off the start of a request: "Jarvis, open Safari" asks to
/// open Safari. "Flash" always works too.
pub fn without_name(input: &str, name: Option<&str>) -> String {
    let trimmed = input.trim_start();
    let Some(name) = name.filter(|n| valid_name(n)) else {
        return trimmed.to_string();
    };
    let pattern = format!(r"(?i)^(?:hey,?\s+)?{},?[:!]?\s+", regex::escape(name));
    match Regex::new(&pattern) {
        Ok(re) => {
            let rest = re.replace(trimmed, "");
            // A request that is only the name stays as it was.
            if rest.trim().is_empty() {
                trimmed.to_string()
            } else {
                rest.into_owned()
            }
        }
        Err(_) => trimmed.to_string(),
    }
}

pub fn spoken(input: &str) -> String {
    static END: OnceLock<Regex> = OnceLock::new();
    static PLEASE: OnceLock<Regex> = OnceLock::new();
    let end = END.get_or_init(|| Regex::new(r"[.!?]+$").unwrap());
    let please = PLEASE.get_or_init(|| Regex::new(r",? please$").unwrap());
    let lower = input.trim().to_lowercase();
    let stripped = end.replace(&lower, "");
    let text = whitespace().replace_all(stripped.trim(), " ");
    please
        .replace(&without_command_prefix(&text), "")
        .into_owned()
}

pub fn chinese_commands(language: &str) -> bool {
    ["auto", "zh", "zh-Hans", "zh-Hant"].contains(&language)
}

const KEYS: [(&str, &str); 29] = [
    ("new tab", "primary+t"),
    ("open a new tab", "primary+t"),
    ("open new tab", "primary+t"),
    ("next tab", "ctrl+tab"),
    ("previous tab", "ctrl+shift+tab"),
    ("last tab", "primary+9"),
    ("reopen closed tab", "primary+shift+t"),
    ("reopen the last tab", "primary+shift+t"),
    ("address bar", "primary+l"),
    ("select the address bar", "primary+l"),
    ("focus the address bar", "primary+l"),
    ("find on page", "primary+f"),
    ("find on this page", "primary+f"),
    ("zoom in", "primary+="),
    ("zoom out", "primary+-"),
    ("reset zoom", "primary+0"),
    ("actual size", "primary+0"),
    ("page down", "pagedown"),
    ("page up", "pageup"),
    ("select all", "primary+a"),
    ("copy selection", "primary+c"),
    ("copy the selection", "primary+c"),
    ("copy selected text", "primary+c"),
    ("bold the selection", "primary+b"),
    ("bold selected text", "primary+b"),
    ("italicize the selection", "primary+i"),
    ("italicize selected text", "primary+i"),
    ("underline the selection", "primary+u"),
    ("underline selected text", "primary+u"),
];

const NAVIGATION: [(&str, &str, &str); 11] = [
    ("go back", "primary+[", "alt+left"),
    ("go forward", "primary+]", "alt+right"),
    ("switch apps", "primary+tab", "alt+tab"),
    ("scroll to the top", "primary+up", "ctrl+home"),
    ("scroll to the bottom", "primary+down", "ctrl+end"),
    ("start of line", "primary+left", "home"),
    ("end of line", "primary+right", "end"),
    (
        "select to the start of the line",
        "primary+shift+left",
        "shift+home",
    ),
    (
        "select to the end of the line",
        "primary+shift+right",
        "shift+end",
    ),
    ("select previous word", "alt+shift+left", "ctrl+shift+left"),
    ("select next word", "alt+shift+right", "ctrl+shift+right"),
];

fn press(text: &str) -> Step {
    Step::with_text("press", text)
}

/// Each phrase maps to one action. Unrecognized clauses go to the model.
pub fn shortcut(text: &str, mac: bool) -> Option<Step> {
    if let Some((_, m, o)) = NAVIGATION.iter().find(|(p, _, _)| *p == text) {
        return Some(press(if mac { m } else { o }));
    }
    if let Some((_, k)) = KEYS.iter().find(|(p, _)| *p == text) {
        return Some(press(k));
    }
    static R: OnceLock<[Regex; 6]> = OnceLock::new();
    let [relative, tab, arrow, scroll, clicks, screenshot] = R.get_or_init(|| {
        [
            Regex::new(r"^(?:go|switch) to (?:the )?((?:next|previous|last) tab)$").unwrap(),
            Regex::new(r"^(?:go to |switch to )?tab ([1-9])$").unwrap(),
            Regex::new(r"^press (?:the )?(left|right|up|down) arrow(?: key)?$").unwrap(),
            Regex::new(
                r"^scroll (up|down)(?: (a (?:little(?: bit)?|bit)(?: more)?|more|again|\d+))?$",
            )
            .unwrap(),
            Regex::new(r"^(?:right|double)[ -]click$").unwrap(),
            Regex::new(r"^(?:take a |copy a )?screenshot$").unwrap(),
        ]
    });
    if let Some(c) = relative.captures(text) {
        let name = c.get(1).unwrap().as_str();
        return KEYS.iter().find(|(p, _)| *p == name).map(|(_, k)| press(k));
    }
    if let Some(c) = tab.captures(text) {
        return Some(press(&format!("primary+{}", &c[1])));
    }
    if let Some(c) = arrow.captures(text) {
        return Some(press(&c[1]));
    }
    if let Some(c) = scroll.captures(text) {
        let amount = c.get(2).map(|m| m.as_str());
        let dy: f64 = match amount {
            Some(a) if a.starts_with("a ") => 200.0,
            None | Some("more") | Some("again") => 600.0,
            Some(n) => n.parse().unwrap_or(600.0),
        };
        return Some(Step {
            dy: Some(if &c[1] == "up" { -dy } else { dy }),
            ..Step::new("scroll")
        });
    }
    if clicks.is_match(text) {
        return Some(Step::new(if text.starts_with("right") {
            "right_click"
        } else {
            "double_click"
        }));
    }
    if screenshot.is_match(text) {
        return Some(Step {
            x: Some(0.0),
            y: Some(0.0),
            w: Some(1000.0),
            h: Some(1000.0),
            ..Step::new("copy_region")
        });
    }
    None
}

/// A typed or spoken request that runs on this computer without a model.
pub fn local(input: &str, language: &str, mac: bool) -> Option<Step> {
    static R: OnceLock<[Regex; 7]> = OnceLock::new();
    let [typed, label, chrome, arrow, open, press_key, record] = R.get_or_init(|| {
        [
            Regex::new(r"(?is)^type (.+)$").unwrap(),
            Regex::new(r"(?is)^label (.+)$").unwrap(),
            Regex::new(r"(?i)^(?:打开|打開|开启|開啟) *(?:Google +)?Chrome[。！.!]?$").unwrap(),
            Regex::new(r"^按下?向([左右上下])[键鍵][。！.!]?$").unwrap(),
            Regex::new(r"^(?:open|go to|take me to) (?:up )?(?:(?:my|the) )?([a-z ]+?|[a-z0-9.-]+\.[a-z]+)(?: (app|folder|website|site))?(?: for me)?(?: in (?:a|my) (?:new )?(?:tab|browser))?(?: for me)?$").unwrap(),
            Regex::new(r"(?is)^press (.+)$").unwrap(),
            Regex::new(r"^record (\d+)(?: seconds?)?$").unwrap(),
        ]
    });
    if let Some(c) = typed.captures(input.trim_start()) {
        if !c[1].trim().is_empty() {
            return Some(Step::with_text("type", &c[1]));
        }
    }
    if let Some(c) = label.captures(input.trim()) {
        return Some(Step {
            x: Some(500.0),
            y: Some(400.0),
            ..Step::with_text("label", &c[1])
        });
    }
    if chinese_commands(language) {
        if chrome.is_match(input.trim()) {
            return Some(Step::with_text("open", "chrome"));
        }
        if let Some(c) = arrow.captures(input.trim()) {
            let key = match &c[1] {
                "左" => "left",
                "右" => "right",
                "上" => "up",
                _ => "down",
            };
            return Some(press(key));
        }
    }
    let text = spoken(input);
    if let Some(c) = open.captures(&text) {
        let name = app_name(&c[1]);
        let kind = c.get(2).map(|m| m.as_str());
        let web = matches!(kind, Some("website" | "site"));
        let address = || {
            let known = ENDINGS.contains(&c[1].rsplit('.').next().unwrap_or(""));
            named_site(&name).or_else(|| known.then(|| site(&c[1])).flatten())
        };
        if web || c[1].contains('.') {
            if let Some(url) = address() {
                return Some(Step::with_text("open", &url));
            }
        }
        if web {
            return None;
        }
        if (kind != Some("app") && FOLDERS.contains(&name.as_str()))
            || (kind != Some("folder") && program(&name).is_some())
        {
            return Some(Step::with_text("open", &name));
        }
        if kind.is_none() {
            if let Some(url) = address() {
                return Some(Step::with_text("open", &url));
            }
        }
    }
    if let Some(step) = shortcut(&text, mac) {
        return Some(step);
    }
    // Normalize each candidate in order; an invalid one falls through, so
    // "don't press enter" stays with the model.
    let spaced = whitespace().replace_all(input.trim(), " ").into_owned();
    for candidate in [
        input.trim().to_string(),
        without_command_prefix(&spaced),
        text.clone(),
    ] {
        if let Some(c) = press_key.captures(&candidate) {
            // People say “Command A”, without a plus.
            let spaced = c[1].split_whitespace().collect::<Vec<_>>().join("+");
            for keys in [&c[1], spaced.as_str()] {
                let chord = normalize_shortcut(keys);
                if is_chord(&chord) {
                    return Some(press(&chord));
                }
            }
        }
    }
    if text == "click" {
        return Some(Step::new("click"));
    }
    if let Some(c) = record.captures(&text) {
        return Some(Step {
            seconds: c[1].parse().ok(),
            ..Step::new("record")
        });
    }
    None
}

/// Resolves "a little more" only right after a successful local scroll.
#[derive(Default)]
pub struct LocalCommands {
    previous: Option<(std::time::Instant, f64)>,
}

impl LocalCommands {
    pub fn reset(&mut self) {
        self.previous = None;
    }
    pub fn matches(&mut self, input: &str, language: &str, mac: bool) -> Option<Step> {
        let spanish = crate::spanish::english(input);
        let input = spanish.as_deref().unwrap_or(input);
        let previous = self.previous.take();
        if let Some((at, direction)) = previous {
            static MORE: OnceLock<Regex> = OnceLock::new();
            static MORE_ZH: OnceLock<Regex> = OnceLock::new();
            let more = MORE.get_or_init(|| {
                Regex::new(r"^(?:a little more|a bit more|scroll a little more)$").unwrap()
            });
            let more_zh = MORE_ZH.get_or_init(|| {
                Regex::new(r"^(?:再滚动一点|再滾動一點|再捲動一點)[。！？.!?]?$").unwrap()
            });
            if at.elapsed().as_millis() < 15000
                && (more.is_match(&spoken(input))
                    || (chinese_commands(language) && more_zh.is_match(input.trim())))
            {
                return Some(Step {
                    dy: Some(direction * 200.0),
                    ..Step::new("scroll")
                });
            }
        }
        local(input, language, mac)
    }
    pub fn completed(&mut self, step: &Step) {
        if step.action == "scroll" {
            if let Some(dy) = step.dy.filter(|d| *d != 0.0) {
                self.previous = Some((std::time::Instant::now(), dy.signum()));
            }
        }
    }
}

pub const EFFECTS: [&str; 8] = [
    "none", "pay", "sign", "delete", "run", "send", "move", "agree",
];

/// The desktop tool, in the Chat Completions shape (`function` nested).
pub fn tool_parameters(pixels: bool) -> Value {
    let number = if pixels {
        json!({ "type": "number", "minimum": 0, "description": "Pixels in the latest screenshot" })
    } else {
        json!({ "type": "number", "minimum": 0, "maximum": 1000 })
    };
    json!({
        "type": "object",
        "required": ["steps"],
        "properties": {
            "done": {
                "type": "boolean",
                "description": "True when these steps surely finish the request, such as opening an app, a shortcut, typing or scrolling. Flash then ends without another screenshot. Leave false when the result needs checking or when any part of the request is still to do, such as pressing something on a website you open.",
            },
            "steps": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_STEPS,
                "items": {
                    "type": "object",
                    "required": ["action", "effect"],
                    "properties": {
                        "action": { "type": "string", "enum": ACTIONS },
                        "x": number, "y": number, "w": number, "h": number,
                        "text": {
                            "type": "string",
                            "description": format!("Literal typing, label or shortcut. For open: a website such as youtube.com, or one of these apps and folders: {}", app_names().join(", ")),
                        },
                        "name": { "type": "string", "description": "For a click: the exact name of the button, link, tab, list item or menu item, from the list of controls, or else the words on it as shown. Flash presses it by that name. An icon without words usually has a name in the list. Leave it out only when there is none." },
                        "dy": { "type": "integer", "description": "Scroll amount. Positive down." },
                        "seconds": { "type": "number", "description": "Recording length, 1–15 seconds" },
                        "effect": {
                            "type": "string",
                            "enum": EFFECTS,
                            "description": "What this step itself causes. pay: buys, books or orders. sign: signs a document. delete: removes anything. send: sends, posts, publishes or shares. move: moves or renames files. run: runs a command. agree: accepts terms, installs or grants access. Otherwise none. Flash asks the person first.",
                        },
                    },
                },
            },
        },
    })
}

pub const TOOL_NAME: &str = "desktop";

/// Steps whose result is predictable enough to end on the model's word,
/// without another look at the screen. Clicks can miss, and anything with an
/// effect is always checked.
pub fn finishes_safely(steps: &[Step]) -> bool {
    !steps.is_empty()
        && steps.iter().all(|s| {
            matches!(
                s.action.as_str(),
                "open" | "press" | "type" | "scroll" | "wait" | "label" | "box" | "line"
            ) && s.effect.as_deref().is_none_or(|e| e == "none")
        })
}

pub fn tool_description(pixels: bool) -> String {
    let scale = if pixels {
        "are absolute pixels in the latest screenshot"
    } else {
        "use 0 to 1000 on each axis"
    };
    format!("Perform 1–{MAX_STEPS} ordered actions per call, including waits. All positions and dimensions {scale}. Inspect the new screen before the next batch.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(value: Value) -> Result<Vec<Step>, String> {
        let mut list = parse_steps(&value)?;
        validate(&mut list)?;
        Ok(list)
    }

    #[test]
    fn opens_websites_in_a_new_tab() {
        let opens = |said: &str| {
            local(said, "en", true)
                .filter(|s| s.action == "open")
                .and_then(|s| s.text)
        };
        for said in [
            "Hey, can you open YouTube for me?",
            "open youtube",
            "Go to YouTube.",
            "Open youtube.com in a new tab",
            "hey flash, take me to the youtube website",
        ] {
            assert_eq!(
                opens(said).as_deref(),
                Some("https://youtube.com"),
                "{said}"
            );
        }
        // The app comes first, and speech often hears "cloud".
        for said in ["Hey, can you open Claude Code?", "open cloud code"] {
            assert_eq!(opens(said).as_deref(), Some("claude"), "{said}");
        }
        assert_eq!(opens("open safari").as_deref(), Some("browser"));
        // A file, an unknown name and a longer request stay with the AI.
        for said in [
            "open notes.md",
            "open report.zip",
            "open the blue folder",
            "open youtube and play music",
        ] {
            assert_eq!(opens(said), None, "{said}");
        }
    }

    #[test]
    fn a_website_is_only_its_name() {
        assert_eq!(site("YouTube.com/").as_deref(), Some("https://youtube.com"));
        assert_eq!(
            site("https://docs.google.com").as_deref(),
            Some("https://docs.google.com")
        );
        for bad in [
            "http://youtube.com",
            "https://evil.com/?q=secret",
            "evil.com/path",
            "user@evil.com",
            "evil.com:8080",
            "127.0.0.1",
            "localhost",
            "printer.local",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "-a.com",
            "youtube",
            "a.com b.com",
            "",
        ] {
            assert_eq!(site(bad), None, "{bad}");
        }
        let list = steps(json!([{"action": "open", "text": "youtube.com"}])).unwrap();
        assert_eq!(list[0].text(), "https://youtube.com");
    }

    #[test]
    fn a_click_can_name_its_button() {
        let list = steps(json!([
            {"action": "click", "name": " Save\n as… ", "x": 10, "y": 20},
            {"action": "click", "name": "Send"},
            {"action": "click", "name": "", "x": 1, "y": 1},
            {"action": "type", "text": "hi", "name": "Message"},
        ]))
        .unwrap();
        assert_eq!(list[0].name.as_deref(), Some("Save as…"));
        assert_eq!((list[1].name.as_deref(), list[1].x), (Some("Send"), None));
        assert_eq!(
            (list[2].name.as_deref(), list[3].name.as_deref()),
            (None, None)
        );
    }

    #[test]
    fn unused_positions_are_ignored() {
        let list = steps(json!([{"action": "press", "text": "primary+t", "x": 0}])).unwrap();
        assert_eq!((list[0].x, list[0].y), (None, None));
    }

    #[test]
    fn rejects_empty_and_long_batches() {
        assert!(steps(json!([])).is_err());
        let nine: Vec<Value> = (0..9).map(|_| json!({"action": "wait"})).collect();
        assert_eq!(steps(json!(nine)).unwrap_err(), "Expected 1–8 actions");
        assert!(steps(json!("click")).is_err());
    }

    #[test]
    fn rejects_unknown_actions_and_bad_fields() {
        assert_eq!(
            steps(json!([{"action": "shell"}])).unwrap_err(),
            "Unsupported action"
        );
        assert_eq!(
            steps(json!([{"action": "type"}])).unwrap_err(),
            "Invalid text"
        );
        assert_eq!(
            steps(json!([{"action": "type", "text": 5}])).unwrap_err(),
            "Invalid text"
        );
        assert_eq!(
            steps(json!([{"action": "open", "text": "terminal"}])).unwrap_err(),
            "Unsupported app"
        );
        assert_eq!(
            steps(json!([{"action": "scroll", "dy": 1.5}])).unwrap_err(),
            "Invalid scroll amount"
        );
        assert_eq!(
            steps(json!([{"action": "scroll", "dy": 4000}])).unwrap_err(),
            "Invalid scroll amount"
        );
        assert_eq!(
            steps(json!([{"action": "record", "seconds": 20}])).unwrap_err(),
            "Record 1–15 seconds"
        );
        assert_eq!(
            steps(json!([{"action": "click", "x": 1001, "y": 3}])).unwrap_err(),
            "Invalid position"
        );
        assert_eq!(
            steps(json!([{"action": "click", "x": "5", "y": 3}])).unwrap_err(),
            "Invalid position"
        );
        assert_eq!(
            steps(json!([{"action": "move"}])).unwrap_err(),
            "Invalid position"
        );
        assert_eq!(
            steps(json!([{"action": "box", "x": 900, "y": 0, "w": 200, "h": 10}])).unwrap_err(),
            "Invalid region"
        );
        assert_eq!(
            steps(json!([{"action": "press", "text": "ctrl++a"}])).unwrap_err(),
            "Unsupported shortcut"
        );
    }

    #[test]
    fn opens_an_installed_app_only_when_it_is_allowed() {
        let mut list = vec![Step::with_text("open", "cursor")];
        assert_eq!(validate(&mut list).unwrap_err(), "Unsupported app");
        validate_with(&mut list, &["Cursor".to_string()]).unwrap();
        assert_eq!(list[0].text(), "Cursor");
        let mut other = vec![Step::with_text("open", "terminal")];
        assert!(validate_with(&mut other, &["Cursor".to_string()]).is_err());
    }

    #[test]
    fn normalizes_names_and_chords() {
        let list = steps(json!([
            {"action": "open", "text": "Google Chrome.app"},
            {"action": "press", "text": "Cmd + Shift + T"},
            {"action": "click", "x": 10, "y": 20},
        ]))
        .unwrap();
        assert_eq!(list[0].text(), "chrome");
        assert_eq!(list[1].text(), "primary+shift+t");
        assert_eq!(normalize_shortcut("+delete"), "+delete");
        assert!(!is_chord("+delete"));
        assert!(!is_chord("ctrl+enter+"));
    }

    #[test]
    fn matches_built_in_commands() {
        let mac = true;
        assert_eq!(
            local("open downloads", "auto", mac),
            Some(Step::with_text("open", "downloads"))
        );
        assert_eq!(
            local("Open up Safari, please.", "auto", mac),
            Some(Step::with_text("open", "browser"))
        );
        assert_eq!(local("open the notes folder", "auto", mac), None);
        assert_eq!(local("go back", "auto", mac), Some(press("primary+[")));
        assert_eq!(local("go back", "auto", false), Some(press("alt+left")));
        assert_eq!(local("press cmd+L", "auto", mac), Some(press("primary+l")));
        assert_eq!(local("don't press enter", "auto", mac), None);
        assert_eq!(
            local("scroll down a bit", "auto", mac).unwrap().dy,
            Some(200.0)
        );
        assert_eq!(local("scroll up", "auto", mac).unwrap().dy, Some(-600.0));
        assert_eq!(
            local("type Hello\nthere", "auto", mac).unwrap().text(),
            "Hello\nthere"
        );
        assert_eq!(local("label Hi", "auto", mac).unwrap().x, Some(500.0));
        assert_eq!(
            local("screenshot", "auto", mac).unwrap().action,
            "copy_region"
        );
        assert_eq!(
            local("record 5 seconds", "auto", mac).unwrap().seconds,
            Some(5.0)
        );
        assert_eq!(local("按向左键", "zh", mac), Some(press("left")));
        assert_eq!(local("find the cheapest flight", "auto", mac), None);
    }

    #[test]
    fn a_little_more_follows_only_a_recent_scroll() {
        let mut local = LocalCommands::default();
        assert_eq!(local.matches("a little more", "auto", true), None);
        let step = local.matches("scroll up", "auto", true).unwrap();
        local.completed(&step);
        assert_eq!(
            local.matches("a little more", "auto", true).unwrap().dy,
            Some(-200.0)
        );
        // Used once, then forgotten.
        assert_eq!(local.matches("a little more", "auto", true), None);
    }

    #[test]
    fn a_custom_name_is_taken_off_the_request() {
        assert_eq!(
            without_name("Jarvis, open Safari", Some("Jarvis")),
            "open Safari"
        );
        assert_eq!(
            without_name("hey jarvis open safari", Some("Jarvis")),
            "open safari"
        );
        assert_eq!(
            without_name("Mr. Bean, scroll down", Some("Mr. Bean")),
            "Mr. Bean, scroll down"
        );
        assert_eq!(
            without_name("Ana-Lu: scroll down", Some("Ana-Lu")),
            "scroll down"
        );
        assert_eq!(
            without_name("Jarvisopen Safari", Some("Jarvis")),
            "Jarvisopen Safari"
        );
        assert_eq!(without_name("Jarvis", Some("Jarvis")), "Jarvis");
        assert_eq!(without_name("open Safari", None), "open Safari");
        // A name can't smuggle a pattern in.
        assert_eq!(without_name("x open", Some(".*")), "x open");
    }

    #[test]
    fn names_are_short_plain_words() {
        for good in ["Jarvis", "Ana-Lu", "Señor Bot", "O’Neil", "R2"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "",
            " Jarvis",
            "2B",
            ".*",
            "a\nb",
            "Mr. Bean",
            "abcdefghijklmnopqrstuvwxy",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn keys_can_be_said_without_a_plus() {
        for text in ["Press Command A", "press command+a"] {
            assert_eq!(local(text, "en", true).unwrap().text(), "primary+a");
        }
        assert!(local("press send now", "en", true).is_none());
        assert!(local("press a b", "en", true).is_none());
    }
}
