//! Names that speech recognition gets wrong: the person's projects and the
//! apps on this Mac. They are given to the recognizer as hints, and what it
//! hears is put right before a command or the AI sees it.

use regex::{Captures, Regex};
use std::collections::BTreeSet;
use std::sync::OnceLock;

/// What the person's own projects and tools are called.
pub const PROJECTS: [&str; 7] = [
    "GrabMe",
    "Parking Management",
    "TidyCamera",
    "Kudos",
    "Flash",
    "Grok",
    "Grok Build",
];
/// Others that come up often.
const COMMON: [&str; 5] = ["Cursor", "Claude", "Claude Code", "YouTube", "Discord"];

/// Apple asks for at most 100 hints.
const HINTS: usize = 100;

/// What each name is heard as. The first ones win.
const HEARD: [(&str, &str); 6] = [
    // “Build” gives away what the word before it was.
    (
        "Grok Build",
        r"(?:gr[aou]c?k+|gr[ou]c|gr[ou]g+|gr[ou]t+|growk|grook|rock|crock|croc|croak|brock) (?:build|bild|bill)",
    ),
    ("Grok", r"gr[ou]c?k+|gr[ou]c|gr[ou]g+|gr[ou]t+|growk|grook"),
    ("GrabMe", r"grab[ -]?m[ei]"),
    ("TidyCamera", r"tid[yi][ -]?(?:camera|cam)"),
    ("Parking Management", r"parking management"),
    ("Kudos", r"[kc]udo[’']?s"),
];

/// The words that show “grab me” is meant as it is, as in “grab me a coffee”.
const ARTICLES: [&str; 11] = [
    "a", "an", "the", "some", "any", "this", "that", "these", "those", "one", "my",
];

/// Letters and digits only, so “What's App” and “WhatsApp” are the same.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// What the recognizer should expect, the most important first.
pub fn hints(call_name: Option<&str>, apps: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    PROJECTS
        .into_iter()
        .chain(call_name)
        .chain(COMMON)
        .chain(apps.iter().map(String::as_str))
        .filter(|name| seen.insert(name.to_lowercase()))
        .take(HINTS)
        .map(str::to_string)
        .collect()
}

/// How a word sounds, roughly: its consonants, with those that sound alike
/// written the same.
fn sound(plain: &str) -> String {
    let mut out = String::new();
    for c in plain.chars() {
        let c = match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h' | 'w' | 'á' | 'é' | 'í' | 'ó' | 'ú' => {
                continue
            }
            'c' | 'q' => 'k',
            'z' => 's',
            'v' => 'b',
            c => c,
        };
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// How many letters have to change to turn one word into the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = before + usize::from(x != *y);
            before = row[j + 1];
            row[j + 1] = cost.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The one name this was probably meant to be. Two that fit equally well are
/// no answer.
fn nearest<'a>(heard: &str, names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let heard = plain(heard);
    let length = heard.chars().count();
    if length == 0 {
        return None;
    }
    let mut best: Option<(usize, &str)> = None;
    let mut tie = false;
    for name in names {
        let wanted = plain(name);
        let off = distance(&heard, &wanted);
        // “The message” isn't the app Messages.
        let plural = format!("{heard}s") == wanted || format!("{wanted}s") == heard;
        let shape = sound(&wanted);
        let same_sound =
            shape.len() >= 3 && shape == sound(&heard) && off * 2 <= wanted.chars().count();
        let first = sound(&heard).chars().next() == shape.chars().next();
        let typo = first && length >= 5 && off <= if length >= 9 { 2 } else { 1 };
        if off > 0 && (plural || !(same_sound || typo)) {
            continue;
        }
        match best {
            Some((least, _)) if off > least => {}
            Some((least, other)) if off == least => tie |= plain(other) != wanted,
            _ => (best, tie) = (Some((off, name)), false),
        }
    }
    best.filter(|_| !tie).map(|(_, name)| name)
}

/// The words of a spoken request with the names in it put right.
pub fn correct(text: &str, apps: &[String]) -> String {
    static R: OnceLock<(Vec<(Regex, &'static str)>, Regex)> = OnceLock::new();
    let (heard, open) = R.get_or_init(|| {
        (
            HEARD
                .iter()
                .map(|(name, p)| (Regex::new(&format!(r"(?i)\b(?:{p})\b")).unwrap(), *name))
                .collect(),
            // What to open, up to the next part of the request.
            Regex::new(r"(?i)\b(open(?: up)?|launch|abre|abrir|ábreme|abra)( (?:the|my|el|la|mi))?( app| aplicación| aplicacion)? (.+?)( app)?([.,!?]|$| (?:and|then|y|e|luego|después) )").unwrap(),
        )
    });
    let mut text = text.to_string();
    for (pattern, name) in heard {
        text = pattern
            .replace_all(&text.clone(), |c: &Captures| {
                let found = c.get(0).unwrap();
                let next = text[found.end()..].split_whitespace().next().unwrap_or("");
                if *name == "GrabMe" && ARTICLES.contains(&next.to_lowercase().as_str()) {
                    return found.as_str().to_string();
                }
                name.to_string()
            })
            .into_owned();
    }
    open.replace_all(&text, |c: &Captures| {
        let part = |i: usize| c.get(i).map_or("", |m| m.as_str());
        let said = part(4);
        // Built-in names already work, and an address is no name.
        let names = || PROJECTS.into_iter().chain(apps.iter().map(String::as_str));
        let (mut name, mut app) = (said, part(5));
        if !crate::commands::known(said) && !said.contains('.') {
            // “What's app” has the word in its name.
            let whole = format!("{said}{app}");
            if let Some(found) = names().find(|n| !app.is_empty() && plain(n) == plain(&whole)) {
                (name, app) = (found, "");
            } else if let Some(found) = nearest(said, names()) {
                name = found;
            }
        }
        format!("{}{}{} {name}{app}{}", part(1), part(2), part(3), part(6))
    })
    .into_owned()
}

/// The recognizer often has several ideas. The first one with the most known
/// names in it is the likeliest; without any, the first one is.
pub fn pick(ideas: &[String], apps: &[String]) -> usize {
    let count = |text: &String| {
        PROJECTS
            .into_iter()
            .chain(COMMON)
            .chain(apps.iter().map(String::as_str))
            .map(str::to_lowercase)
            .collect::<BTreeSet<_>>()
            .iter()
            .filter(|name| says(text, name))
            .count()
    };
    let counts: Vec<usize> = ideas.iter().map(count).collect();
    let most = counts.iter().max().copied().unwrap_or(0);
    counts.iter().position(|c| *c == most).unwrap_or(0)
}

/// Whether the text has this name in it, as whole words. “Tidy Camera” is
/// TidyCamera too.
fn says(text: &str, name: &str) -> bool {
    let name = plain(name);
    if name.chars().count() < 3 {
        return false;
    }
    let words: Vec<String> = text.split_whitespace().map(plain).collect();
    (0..words.len()).any(|from| {
        let mut joined = String::new();
        words[from..].iter().any(|word| {
            joined.push_str(word);
            joined == name
        })
    })
}

/// The installed apps a request names. Only these can be opened besides the
/// built-in list, so an AI can't choose one the person didn't mention. “The
/// Discord website” isn't the app.
pub fn mentioned(request: &str, apps: &[String]) -> Vec<String> {
    let web = ["website", "site", "web", "sitio", "página"]
        .iter()
        .any(|word| says(request, word));
    apps.iter()
        .filter(|name| says(request, name))
        .filter(|name| !(web && crate::commands::named_site(&name.to_lowercase()).is_some()))
        .cloned()
        .collect()
}

/// The installed app that a request opens, when that is all it asks for.
pub fn opens(input: &str, apps: &[String]) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let open = R.get_or_init(|| {
        Regex::new(r"^(?:open(?: up)?|launch) (?:(?:the|my) )?(.+?)(?: app)?(?: for me)?$").unwrap()
    });
    let english = crate::spanish::english(input);
    let text = crate::commands::spoken(english.as_deref().unwrap_or(input));
    let wanted = plain(&open.captures(&text)?[1]);
    apps.iter().find(|name| plain(name) == wanted).cloned()
}

/// The installed app with exactly this name.
pub fn installed<'a>(name: &str, apps: &'a [String]) -> Option<&'a String> {
    let name = plain(name.trim().trim_end_matches(".app"));
    apps.iter()
        .find(|app| !name.is_empty() && plain(app) == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<String> {
        [
            "Cursor",
            "WhatsApp",
            "Clock",
            "Messages",
            "Notes",
            "Photos",
            "Discord",
            "Terminal",
            "Linear",
            "Final Cut Pro",
        ]
        .map(String::from)
        .into()
    }

    #[test]
    fn names_are_put_right() {
        for (heard, meant) in [
            ("Grog build", "Grok Build"),
            ("open grot build", "open Grok Build"),
            ("start a rock build", "start a Grok Build"),
            ("ask Grock about it", "ask Grok about it"),
            ("pregúntale a grot", "pregúntale a Grok"),
            ("open grab me", "open GrabMe"),
            (
                "open the tidy camera project",
                "open the TidyCamera project",
            ),
            ("busca parking management", "busca Parking Management"),
            ("find cudos", "find Kudos"),
            ("open curser", "open Cursor"),
            ("Open coarser.", "Open Cursor."),
            (
                "abre course or y escribe hola",
                "abre Cursor y escribe hola",
            ),
            ("open the curser app", "open the Cursor app"),
            ("open what's app and say hi", "open WhatsApp and say hi"),
            ("abre lineal", "abre Linear"),
        ] {
            assert_eq!(correct(heard, &apps()), meant);
        }
    }

    #[test]
    fn other_words_stay() {
        for text in [
            "grab me a coffee",
            "Grab me the link",
            "the green build failed",
            "a great build",
            "play some rock",
            "move the cursor to the left",
            "open the block",
            "open the message",
            "open the course",
            "open a new tab",
            "open notes",
            "open cloud code",
            "open youtube.com",
            "I need a group",
            "open the first result and scroll down",
            "abre la primera foto",
        ] {
            assert_eq!(correct(text, &apps()), text);
        }
    }

    #[test]
    fn two_names_that_fit_are_no_answer() {
        let apps = ["Marker", "Marked"].map(String::from);
        assert_eq!(correct("open markes", &apps), "open markes");
    }

    #[test]
    fn hints_start_with_the_projects_and_are_limited() {
        let many: Vec<String> = (0..300).map(|i| format!("App {i}")).collect();
        let hints = hints(Some("Jarvis"), &many);
        assert_eq!(hints.len(), HINTS);
        assert_eq!(hints[..7], PROJECTS);
        assert!(hints.contains(&"Jarvis".to_string()));
        assert!(hints.contains(&"App 0".to_string()));
        let twice = super::hints(Some("flash"), &["cursor".into()]);
        assert_eq!(twice.len(), PROJECTS.len() + COMMON.len());
    }

    #[test]
    fn an_idea_with_a_known_name_wins() {
        let ideas = ["open grown build", "open grok build", "open grow build"].map(String::from);
        assert_eq!(pick(&ideas, &apps()), 1);
        let plain = ["scroll down", "scroll town"].map(String::from);
        assert_eq!(pick(&plain, &apps()), 0);
        assert_eq!(pick(&[], &apps()), 0);
    }

    #[test]
    fn opening_an_installed_app_needs_no_ai() {
        for text in [
            "Open Cursor.",
            "hey flash, open the cursor app",
            "abre Cursor",
            "Launch Cursor, please",
        ] {
            assert_eq!(opens(text, &apps()).as_deref(), Some("Cursor"), "{text}");
        }
        for text in [
            "open Cursor and write hello",
            "don't open Cursor",
            "open Figma",
            "Cursor",
        ] {
            assert_eq!(opens(text, &apps()), None, "{text}");
        }
    }

    #[test]
    fn only_apps_in_the_request_are_mentioned() {
        assert_eq!(
            mentioned("open Cursor and then final cut pro", &apps()),
            ["Cursor", "Final Cut Pro"]
        );
        assert_eq!(mentioned("open Discord", &apps()), ["Discord"]);
        assert!(mentioned("open the Discord website", &apps()).is_empty());
        assert!(mentioned("find the terminals nearby", &apps()).is_empty());
    }
}
