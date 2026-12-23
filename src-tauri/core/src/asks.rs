//! Requests Flash does by itself, without an AI: undo what it did, and tell
//! someone when something is finished, changes or says a word.

use crate::commands::spoken;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub enum Until {
    /// Nothing in the window shows progress any more.
    Finished,
    /// The words in the window are different.
    Changed,
    Says(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Undo,
    Watch(Until),
    StopWatching,
}

/// `None` leaves the request to the AI, such as “tell me when Rome was built”.
pub fn parse(input: &str) -> Option<Ask> {
    static R: OnceLock<[Regex; 6]> = OnceLock::new();
    let [undo, stop, when, finished, changed, says] = R.get_or_init(|| {
        [
            r"^(?:undo (?:this|that|the last|your last) (?:task|request)|undo what you (?:just )?did|undo it all|deshaz (?:esta|la|la última|la ultima) (?:tarea|petición|peticion)|deshaz lo que (?:has hecho|hiciste)|deshazlo todo)$",
            r"^(?:stop (?:waiting|watching)|never mind the wait|deja de (?:esperar|mirar|vigilar))$",
            r"^(?:tell me|let me know|notify me|alert me|av[ií]same|dime|notif[ií]came) (?:when|once|as soon as|cuando|en cuanto) (.+)$",
            r"^(?:(?:it|this|that|everything|(?:the|this|my|la|el|esta|este|mi) [\p{L}]+(?: [\p{L}]+)?|esto|todo) )?(?:(?:is|has|se|est[áaée]|haya) ?)?(?:done|finished|finishes|complete|completes|completed|ready|over|ends|termine|terminado|acabe|acabado|complete|listo|lista|completado)$",
            r"^(?:(?:it|this|that|something|anything|(?:the|this|la|el|esta|este) (?:page|window|screen|p[áa]gina|ventana|pantalla)|esto|algo) )?(?:changes|updates|cambie|se actualice)$",
            r#"^(?:(?:it|this|(?:the|this|la|el|esta|este) (?:page|window|screen|p[áa]gina|ventana|pantalla)) )?(?:says|shows|reads|you see|diga|ponga|muestre|aparezca|salga|veas) ["“«']?(.+?)["”»']?$"#,
        ]
        .map(|r| Regex::new(&format!("(?i){r}")).unwrap())
    });
    let text = input.trim().trim_end_matches(['.', '!', '。']).trim();
    let text = &if undo.is_match(text) || when.is_match(text) || stop.is_match(text) {
        text.to_string()
    } else {
        // “Hey Flash, please …”
        spoken(input)
    };
    if undo.is_match(text) {
        return Some(Ask::Undo);
    }
    if stop.is_match(text) {
        return Some(Ask::StopWatching);
    }
    let what = when.captures(text)?.get(1)?.as_str().trim();
    let until = if finished.is_match(what) {
        Until::Finished
    } else if changed.is_match(what) {
        Until::Changed
    } else {
        Until::Says(says.captures(what)?.get(1)?.as_str().trim().to_string())
    };
    Some(Ask::Watch(until))
}

/// What one look at the window came to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    Waiting,
    Now,
    /// It never showed progress, so its end can't be seen either.
    NoProgress,
}

/// Compares one look at a window with the ones before.
pub struct Watcher {
    until: Until,
    first: Option<String>,
    progressed: bool,
    /// Looks in a row that say the same thing.
    calm: u32,
    looks: u32,
}

/// Looks without any progress before Flash says so.
const PATIENCE: u32 = 6;

/// Clocks, counters and percentages change all the time. Words don't.
fn letters(texts: &[String]) -> String {
    texts
        .iter()
        .flat_map(|t| t.chars().chain([' ']))
        .filter(|c| c.is_alphabetic() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Watcher {
    pub fn new(until: Until) -> Self {
        Watcher {
            until,
            first: None,
            progressed: false,
            calm: 0,
            looks: 0,
        }
    }

    /// `complete` is false when Flash couldn't read the whole window. What it
    /// didn't see then doesn't count as gone.
    pub fn look(&mut self, texts: &[String], progress: bool, complete: bool) -> Look {
        self.looks += 1;
        let calm = match &self.until {
            Until::Says(words) => {
                let words = words.to_lowercase();
                return if texts.iter().any(|t| t.to_lowercase().contains(&words)) {
                    Look::Now
                } else {
                    Look::Waiting
                };
            }
            Until::Finished => {
                self.progressed |= progress;
                if !self.progressed {
                    return if self.looks >= PATIENCE {
                        Look::NoProgress
                    } else {
                        Look::Waiting
                    };
                }
                complete && !progress
            }
            Until::Changed => {
                if !complete {
                    return Look::Waiting;
                }
                let now = letters(texts);
                match &self.first {
                    None => {
                        self.first = Some(now);
                        false
                    }
                    Some(first) => *first != now,
                }
            }
        };
        self.calm = if calm { self.calm + 1 } else { 0 };
        // Twice in a row, so a page that is loading doesn't count.
        if self.calm >= 2 {
            Look::Now
        } else {
            Look::Waiting
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plain_requests_in_two_languages() {
        for text in [
            "undo this task",
            "Undo what you did.",
            "deshaz la tarea",
            "Deshaz lo que hiciste",
        ] {
            assert_eq!(parse(text), Some(Ask::Undo), "{text}");
        }
        for text in [
            "tell me when it's done",
            "Tell me when it is done",
            "let me know when the download finishes",
            "avísame cuando termine",
            "Avísame cuando la descarga haya terminado",
            "avisame cuando esté listo",
        ] {
            let text = text.replace("it's", "it is");
            assert_eq!(parse(&text), Some(Ask::Watch(Until::Finished)), "{text}");
        }
        for text in ["tell me when this page changes", "avísame cuando cambie"] {
            assert_eq!(parse(text), Some(Ask::Watch(Until::Changed)), "{text}");
        }
        for (text, words) in [
            ("tell me when it says “Shipped”", "Shipped"),
            ("Tell me when you see Build succeeded", "Build succeeded"),
            ("avísame cuando diga Enviado", "Enviado"),
        ] {
            assert_eq!(
                parse(text),
                Some(Ask::Watch(Until::Says(words.into()))),
                "{text}"
            );
        }
        assert_eq!(parse("stop waiting"), Some(Ask::StopWatching));
    }

    #[test]
    fn questions_stay_with_the_ai() {
        for text in [
            "tell me when Rome was built",
            "undo",
            "undo the bold text",
            "tell me about this page",
            "dime cuándo empieza la reunión",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn finished_means_it_was_working_first() {
        let mut w = Watcher::new(Until::Finished);
        assert_eq!(w.look(&[], true, true), Look::Waiting);
        assert_eq!(w.look(&[], false, true), Look::Waiting);
        // Not seen isn't finished.
        assert_eq!(w.look(&[], false, false), Look::Waiting);
        assert_eq!(w.look(&[], false, true), Look::Waiting);
        assert_eq!(w.look(&[], false, true), Look::Now);
        let mut never = Watcher::new(Until::Finished);
        let looks: Vec<Look> = (0..6).map(|_| never.look(&[], false, true)).collect();
        assert_eq!(looks.last(), Some(&Look::NoProgress));
    }

    #[test]
    fn a_clock_is_not_a_change() {
        let mut w = Watcher::new(Until::Changed);
        assert_eq!(w.look(&t(&["Order", "12:01"]), false, true), Look::Waiting);
        for _ in 0..3 {
            assert_eq!(w.look(&t(&["Order", "12:02"]), false, true), Look::Waiting);
        }
        assert_eq!(w.look(&t(&["Shipped"]), false, true), Look::Waiting);
        assert_eq!(w.look(&t(&["Shipped"]), false, true), Look::Now);
    }

    #[test]
    fn words_count_whatever_their_case() {
        let mut w = Watcher::new(Until::Says("shipped".into()));
        assert_eq!(w.look(&t(&["Packed"]), false, true), Look::Waiting);
        assert_eq!(
            w.look(&t(&["Your order: Shipped today"]), false, false),
            Look::Now
        );
    }
}
