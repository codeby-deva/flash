//! What Flash says in Spanish. The engine works with English inside; this runs
//! just before a message reaches the person. AI answers are never changed.

use regex::Regex;
use std::sync::OnceLock;

/// One message per line: English, a bar, Spanish. `{gaps}` keep their names.
const ES: &str = include_str!("es.txt");

type Table = (
    std::collections::HashMap<&'static str, &'static str>,
    Vec<(Regex, &'static str)>,
);

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let gap = Regex::new(r"\\\{(\w+)\\\}").unwrap();
        let mut exact = std::collections::HashMap::new();
        let mut filled = Vec::new();
        for (en, es) in ES.lines().filter_map(|l| l.split_once('|')) {
            if en.contains('{') {
                let pattern = regex::escape(en);
                let pattern = gap.replace_all(&pattern, "(?P<$1>.+?)");
                filled.push((Regex::new(&format!("(?s)^{pattern}$")).unwrap(), es));
            } else {
                exact.insert(en, es);
            }
        }
        (exact, filled)
    })
}

/// Only whole messages Flash itself writes, such as a label or “Done”.
pub fn exact(language: &str, text: &str) -> String {
    (language == "es")
        .then(|| table().0.get(text).map(|t| t.to_string()))
        .flatten()
        .unwrap_or_else(|| text.to_string())
}

/// A message, also with a name or a number filled in. The filled part, such as
/// a button's name, stays as it is.
pub fn say(language: &str, text: &str) -> String {
    if language != "es" {
        return text.to_string();
    }
    if let Some(rest) = text.strip_prefix("Paused · ") {
        return format!("En pausa · {}", say(language, rest));
    }
    if let Some(whole) = table().0.get(text) {
        return whole.to_string();
    }
    for (pattern, es) in &table().1 {
        if let Some(found) = pattern.captures(text) {
            let mut out = String::new();
            let mut rest = *es;
            while let Some((before, after)) = rest.split_once('{') {
                let (name, after) = after.split_once('}').unwrap_or((after, ""));
                out.push_str(before);
                out.push_str(found.name(name).map_or("", |m| m.as_str()));
                rest = after;
            }
            out.push_str(rest);
            return out;
        }
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_keep_names_as_they_are() {
        for (en, es) in [
            ("Done", "Hecho"),
            ("Opening Safari", "Abriendo Safari"),
            (
                "Flash will click “Stop {now}” in Mail.",
                "Flash hará clic en “Stop {now}” en Mail.",
            ),
            (
                "Paused · The target changed. Ask again.",
                "En pausa · Cambió el destino. Pídelo otra vez.",
            ),
            ("Your report is ready.", "Your report is ready."),
        ] {
            assert_eq!(say("es", en), es);
            assert_eq!(say("en", en), en);
        }
        assert_eq!(exact("es", "Opening Safari"), "Opening Safari");
    }

    #[test]
    fn gaps_match() {
        let gap = Regex::new(r"\{\w+\}").unwrap();
        let gaps = |t: &str| {
            let mut all: Vec<_> = gap.find_iter(t).map(|m| m.as_str().to_string()).collect();
            all.sort();
            all
        };
        for line in ES.lines() {
            let (en, es) = line.split_once('|').expect(line);
            assert!(!es.is_empty() && !es.contains('|'), "{line}");
            assert_eq!(gaps(en), gaps(es), "{line}");
        }
    }

    /// Messages for the AI, names of apps and services, and parts of requests.
    const NOT_SHOWN: &[&str] = &[
        "You are Flash,",
        "Positions ",
        "Answer briefly",
        "Updated screen",
        "Nothing was done",
        "Nothing on the screen",
        "That control was outside",
        "Several things on",
        "That place is covered",
        "The screen changed",
        "Expected 1–",
        "Unsupported action",
        "Unsupported app",
        "Unsupported shortcut",
        "Unsupported request",
        "Invalid text",
        "Invalid scroll",
        "Invalid position",
        "Invalid region",
        "Record 1–15",
        "Pixels in the",
        "True when these",
        "Literal typing",
        "For a click:",
        "Scroll amount",
        "Recording length",
        "What this step",
        "Perform 1–",
        "No visible change",
        "Checked: ",
        "No actions ran.",
        "The first {ran}",
        "The screenshot is",
        "The user's own notes",
        "The user calls you",
        "Carry on with this request",
        "{INSTRUCTIONS}",
        "{endpoint}",
        "{id} {}",
        // Names, and labels in the report, which stays in English.
        "System Settings",
        "Photo Booth",
        "Google Chrome",
        "Vercel AI Gateway",
        "Custom gateway",
        "OpenAI Realtime",
        "Gemini Live",
        "Flash on this Mac",
        "MonstarX Studio",
        "MiniCPM Live",
        "Forward Delete",
        "Claude Code",
        "Ctrl + Shift",
        "This connection",
        "That connection",
        "Asks before",
        "Click and type",
        "See the screen",
        // The pages translate this one, or it can't be seen.
        "Unknown window.",
        "Full screen",
        "Untrusted screen data",
        "Parking Management",
        "Grok Build",
        "Installed apps this",
        "Desplázate",
        "{verb} “{}”?",
    ];

    /// Every sentence in the Rust code is in the table or listed above, so a
    /// new message can't stay in English by accident.
    #[test]
    fn every_message_is_translated() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        let mut folders = vec![root.join("../src"), root.join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        let comment = Regex::new(r"(?m)^\s*//.*$").unwrap();
        let text = Regex::new(
            r#"(eprintln!\(\s*|Regex::new\(\s*|expect\(\s*|\br|bearer: )?"((?:[^"\\]|\\.)*)""#,
        )
        .unwrap();
        let join = Regex::new(r"\\\n\s*").unwrap();
        let sentence = Regex::new(r"^[A-Z“{].*[a-z].* ").unwrap();
        // Only for reading voices and history; the pages translate those.
        let skip = [
            "speech.rs",
            "history.rs",
            "languages.rs",
            "presets.rs",
            "words.rs",
        ];
        let gap = Regex::new(r"\{\w*\}").unwrap();
        let blank = |t: &str| gap.replace_all(t, "{}").into_owned();
        let known: std::collections::HashSet<String> = ES
            .lines()
            .filter_map(|l| l.split_once('|'))
            .map(|(en, _)| blank(en))
            .collect();
        let mut missing = Vec::new();
        for file in files {
            if skip.contains(&file.file_name().unwrap().to_str().unwrap()) {
                continue;
            }
            let code = std::fs::read_to_string(&file).unwrap();
            let code = code.split("#[cfg(test)]\nmod tests").next().unwrap();
            let code = comment.replace_all(code, "");
            for found in text.captures_iter(&code) {
                if found.get(1).is_some() {
                    continue;
                }
                let said = join.replace_all(&found[2], "");
                let said = said.strip_prefix("Paused · ").unwrap_or(&said);
                if sentence.is_match(said)
                    && !NOT_SHOWN.iter().any(|n| said.starts_with(n))
                    && !known.contains(&blank(said))
                {
                    missing.push(format!("{}: {said}", file.display()));
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }
}
