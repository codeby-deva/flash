//! When Flash asks first, what the question says, and whether the screen still
//! matches what was approved. Port of `app/controls/guard.js` (rules),
//! `app/controls/question.js` and `patchMatches` in `app/controls/review.js`.

use crate::commands::Step;
use base64::Engine;
use image::{DynamicImage, GenericImageView, RgbaImage};
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

fn safe_key() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^(?:tab|shift\+tab|escape|left|right|up|down|home|end|pageup|pagedown|primary\+[lfta=\-1-9]|ctrl\+(?:shift\+)?tab)$").unwrap()
    })
}

/// A control's name comes from the active app and cannot establish intent.
pub fn needs_review(step: &Step) -> bool {
    if step.is_click() {
        return true;
    }
    if step.action == "press" {
        return !safe_key().is_match(step.text());
    }
    ["record", "copy_region", "type"].contains(&step.action.as_str())
}

pub fn mutates(step: &Step) -> bool {
    step.is_click() || ["type", "press", "scroll", "open"].contains(&step.action.as_str())
}

/// Whether this review mode asks about a step of this cost. A numbered
/// selection always asks, and so do money, passwords and signatures.
pub fn asks(mode: &str, kind: Option<&str>, numbered: bool) -> bool {
    if numbered || crate::cost::always(kind) {
        return true;
    }
    match mode {
        "never" => false,
        "matters" => kind.is_some(),
        _ => true,
    }
}

pub fn review_level(mode: Option<&str>) -> &'static str {
    match mode {
        Some("all") => "all",
        Some("never") => "never",
        _ => "matters",
    }
}

/// Show line breaks and hidden characters, so nothing in the text is invisible.
pub fn visible(text: &str) -> String {
    static NL: OnceLock<Regex> = OnceLock::new();
    static HIDDEN: OnceLock<Regex> = OnceLock::new();
    static EMOJI_END: OnceLock<Regex> = OnceLock::new();
    let nl = NL.get_or_init(|| Regex::new(r"\r\n?|\n").unwrap());
    let hidden = HIDDEN.get_or_init(|| Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}ᅟᅠㅤﾠ]").unwrap());
    let emoji_end =
        EMOJI_END.get_or_init(|| Regex::new(r"\p{Extended_Pictographic}\u{FE0F}?$").unwrap());
    let text = nl.replace_all(text, "↵\n").replace('\t', "⇥");
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in hidden.find_iter(&text) {
        out.push_str(&text[last..m.start()]);
        let c = m.as_str().chars().next().unwrap();
        // Emoji are often several characters joined by an invisible one.
        if c == '\n' || (c == '\u{200D}' && emoji_end.is_match(&text[..m.start()])) {
            out.push(c);
        } else {
            out.push_str(&format!("[U+{:04X}]", c as u32));
        }
        last = m.end();
    }
    out.push_str(&text[last..]);
    out
}

pub fn key_names(chord: &str, mac: bool) -> String {
    chord
        .split('+')
        .map(|key| {
            let named = if mac {
                match key {
                    "primary" | "meta" => Some("⌘"),
                    "ctrl" => Some("⌃"),
                    "alt" => Some("⌥"),
                    "shift" => Some("⇧"),
                    "enter" => Some("Return"),
                    "backspace" => Some("Delete"),
                    "delete" => Some("Forward Delete"),
                    _ => None,
                }
            } else {
                match key {
                    "primary" => Some("Ctrl"),
                    "meta" => Some("Win"),
                    "enter" => Some("Enter"),
                    _ => None,
                }
            };
            named.map(str::to_string).unwrap_or_else(|| {
                let mut chars = key.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default()
            })
        })
        .collect::<Vec<_>>()
        .join(if mac { " " } else { " + " })
}

/// The words of an approval. They come only from what this computer can see:
/// the action, the app in front and the exact text — never the model's plan.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Question {
    pub title: String,
    pub details: String,
    pub no: String,
    pub yes: String,
    pub how: String,
    pub spoken: bool,
    pub click: bool,
}

pub struct Proposal<'a> {
    pub step: &'a Step,
    /// The name of the control, when this computer can read it.
    pub item: Option<&'a str>,
    pub kind: Option<&'a str>,
    /// The app's display name.
    pub app: Option<&'a str>,
    /// Words Flash typed earlier in the same window.
    pub words: &'a str,
    pub hand: bool,
}

pub fn question(p: &Proposal, voice: bool, keys: &str, mac: bool, language: &str) -> Question {
    let t = |text: &str| crate::words::say(language, text);
    let step = p.step;
    let action = step.action.as_str();
    let click = step.is_click();
    let where_ = p.app.unwrap_or("");
    let pressing = || {
        let keys = key_names(step.text(), mac);
        if where_.is_empty() {
            t(&format!("Flash will press {keys}."))
        } else {
            t(&format!("Flash will press {keys} in {where_}."))
        }
    };
    let clicking = |name: &str| {
        if where_.is_empty() {
            t(&format!("Flash will click “{name}”."))
        } else {
            t(&format!("Flash will click “{name}” in {where_}."))
        }
    };
    let effect = || -> String {
        if action == "type" {
            return format!("“{}”", visible(step.text()));
        }
        if action == "press" {
            return pressing();
        }
        if let Some(name) = p.item {
            return clicking(&visible(name));
        }
        t("Flash can’t read what this button does. Check the picture first.")
    };
    let in_app = || {
        if where_.is_empty() {
            String::new()
        } else {
            t(&format!("In {where_}."))
        }
    };
    let (title, details, no): (String, String, &str) = match p.kind {
        Some("pay") => ("Pay for this?".into(), effect(), "Don’t pay"),
        Some("secret") => ("Type into a password field?".into(), effect(), "Don’t type"),
        Some("sign") => ("Sign this?".into(), effect(), "Don’t sign"),
        Some("delete") => ("Delete this?".into(), effect(), "Keep it"),
        Some("send") => {
            let details = if !p.words.is_empty() && action != "type" {
                format!("“{}”\n{}", visible(p.words), effect())
            } else {
                effect()
            };
            ("Send this?".into(), details, "Don’t send")
        }
        Some("run") => {
            let details = if action == "type" {
                effect()
            } else if !p.words.is_empty() {
                visible(p.words)
            } else {
                effect()
            };
            ("Run this command?".into(), details, "Don’t run")
        }
        Some("move") => ("Move or rename this?".into(), effect(), "Cancel"),
        _ if action == "record" => (
            format!(
                "Record your screen for {} seconds?",
                step.seconds.unwrap_or(0.0) as i64
            ),
            if mac {
                t("Video only, no sound. It saves to your Movies folder.")
            } else {
                t("Video only, no sound. It saves to your Videos folder.")
            },
            "Cancel",
        ),
        _ if action == "copy_region" => (
            "Copy a picture of your screen?".into(),
            t("It replaces what’s on your clipboard."),
            "Cancel",
        ),
        _ if action == "type" => ("Type this?".into(), effect(), "Cancel"),
        _ if action == "press" => (
            format!("Press {}?", key_names(step.text(), mac)),
            in_app(),
            "Cancel",
        ),
        _ => match p.item {
            Some(name) => {
                let verb = match action {
                    "double_click" => "Double-click",
                    "right_click" => "Right-click",
                    _ => "Click",
                };
                let details = if p.kind == Some("agree") {
                    t("This can give access or accept terms.")
                } else {
                    in_app()
                };
                (format!("{verb} “{}”?", visible(name)), details, "Cancel")
            }
            None => ("Click here?".into(), effect(), "Cancel"),
        },
    };
    let (title, no) = (t(&title), t(no));
    let spoken = voice && !p.hand;
    let how = if p.hand {
        if keys.is_empty() {
            "Click Allow to continue. Voice can’t approve this.".to_string()
        } else {
            format!("Click Allow or press {keys}. Voice can’t approve this.")
        }
    } else if spoken {
        format!("Say “Allow” or “{no}”")
    } else if keys.is_empty() {
        String::new()
    } else {
        format!("{keys} allows. Esc cancels.")
    };
    Question {
        title,
        details,
        no,
        yes: t("Allow"),
        how: t(&how),
        spoken,
        click,
    }
}

/// Decode a `data:image/...;base64,` URL.
pub fn decode(frame: &str) -> Option<DynamicImage> {
    let (_, data) = frame.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let image = image::load_from_memory(&bytes).ok()?;
    (image.width() > 0 && image.height() > 0).then_some(image)
}

/// The width and height of a picture, without reading all of it.
pub fn size(frame: &str) -> Option<(u32, u32)> {
    let (_, data) = frame.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

pub fn png_url(image: &DynamicImage) -> String {
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    )
}

/// The marker inside a cropped click preview.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Marker {
    pub x: u32,
    pub y: u32,
}

/// The patch around a click, or the whole image for anything else.
pub fn region(image: &DynamicImage, step: &Step) -> (DynamicImage, Option<Marker>) {
    let (width, height) = image.dimensions();
    if !step.is_click() || step.x.is_none() || step.y.is_none() {
        return (image.clone(), None);
    }
    let (sx, sy) = (step.x.unwrap_or(0.0), step.y.unwrap_or(0.0));
    let w = width.min(240);
    let h = height.min(108);
    let px = (sx * width as f64 / 1000.0).round();
    let py = (sy * height as f64 / 1000.0).round();
    let x = ((px - w as f64 / 2.0).round().max(0.0) as u32).min(width - w);
    let y = ((py - h as f64 / 2.0).round().max(0.0) as u32).min(height - h);
    let marker = Marker {
        x: (px as u32).min(width - 1) - x,
        y: (py as u32).min(height - 1) - y,
    };
    (image.crop_imm(x, y, w, h), Some(marker))
}

fn pixels(image: &DynamicImage) -> RgbaImage {
    image.to_rgba8()
}

/// Compare the same patch of the approved and the current screen. Small JPEG
/// noise and a blinking caret pass; a new button does not.
pub fn patch_matches(old: &str, current: &str, step: &Step) -> bool {
    let Some(a) = decode(old) else { return false };
    if old == current {
        return true;
    }
    let Some(b) = decode(current) else {
        return false;
    };
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let (first, _) = region(&a, step);
    let (second, _) = region(&b, step);
    let (first, second) = (pixels(&first), pixels(&second));
    if first.as_raw().is_empty() || first.as_raw().len() != second.as_raw().len() {
        return false;
    }
    let count = first.as_raw().len() / 4;
    let limit = 320usize.min(((count as f64) * 0.003).ceil() as usize);
    let mut different = 0usize;
    for (p, q) in first.pixels().zip(second.pixels()) {
        let delta = (p[0] as i32 - q[0] as i32).abs()
            + (p[1] as i32 - q[1] as i32).abs()
            + (p[2] as i32 - q[2] as i32).abs();
        if delta > 84 {
            different += 1;
            if different > limit {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn frame(fill: [u8; 4], dot: Option<(u32, u32)>) -> String {
        let mut img = RgbaImage::from_pixel(400, 300, Rgba(fill));
        if let Some((x, y)) = dot {
            for dx in 0..40 {
                for dy in 0..40 {
                    img.put_pixel(x + dx, y + dy, Rgba([255, 0, 0, 255]));
                }
            }
        }
        png_url(&DynamicImage::ImageRgba8(img))
    }

    fn click(x: f64, y: f64) -> Step {
        Step {
            x: Some(x),
            y: Some(y),
            ..Step::new("click")
        }
    }

    #[test]
    fn review_rules() {
        assert!(needs_review(&click(1.0, 1.0)));
        assert!(!needs_review(&Step::with_text("press", "primary+l")));
        assert!(needs_review(&Step::with_text("press", "enter")));
        assert!(needs_review(&Step::with_text("type", "hi")));
        assert!(!needs_review(&Step::new("scroll")));
        assert!(asks("matters", Some("send"), false));
        assert!(!asks("matters", None, false));
        // “Never” still asks before what can't be taken back.
        for kind in ["pay", "secret", "sign"] {
            assert!(asks("never", Some(kind), false), "{kind}");
        }
        assert!(!asks("never", Some("send"), false));
        assert!(asks("never", None, true));
        assert!(asks("all", None, false));
        assert_eq!(review_level(Some("bogus")), "matters");
    }

    #[test]
    fn hidden_characters_are_shown() {
        assert_eq!(visible("a\tb\nc"), "a⇥b↵\nc");
        assert_eq!(visible("x\u{202E}y"), "x[U+202E]y");
        assert_eq!(visible("👨\u{200D}💻"), "👨\u{200D}💻");
        assert_eq!(visible("a\u{200D}b"), "a[U+200D]b");
    }

    #[test]
    fn question_words() {
        let step = Step {
            effect: Some("send".into()),
            ..click(500.0, 500.0)
        };
        let q = question(
            &Proposal {
                step: &step,
                item: None,
                kind: Some("send"),
                app: Some("Mail"),
                words: "Hi Bob",
                hand: true,
            },
            false,
            "⌘ ⇧ Return",
            true,
            "en",
        );
        assert_eq!(q.title, "Send this?");
        assert_eq!(
            q.details,
            "“Hi Bob”\nFlash can’t read what this button does. Check the picture first."
        );
        assert_eq!(q.no, "Don’t send");
        assert_eq!(
            q.how,
            "Click Allow or press ⌘ ⇧ Return. Voice can’t approve this."
        );
        let keys = Step::with_text("press", "primary+shift+t");
        let q = question(
            &Proposal {
                step: &keys,
                item: None,
                kind: None,
                app: None,
                words: "",
                hand: false,
            },
            false,
            "",
            true,
            "en",
        );
        assert_eq!(q.title, "Press ⌘ ⇧ T?");
        // In Spanish, only Flash's own words change.
        let q = question(
            &Proposal {
                step: &click(500.0, 500.0),
                item: Some("Delete all"),
                kind: Some("delete"),
                app: Some("Notes"),
                words: "",
                hand: false,
            },
            false,
            "⌘ ⇧ Return",
            true,
            "es",
        );
        assert_eq!(
            [&q.title, &q.details, &q.no, &q.yes, &q.how],
            [
                "¿Borrar esto?",
                "Flash hará clic en “Delete all” en Notes.",
                "Conservarlo",
                "Permitir",
                "⌘ ⇧ Return permite. Esc cancela.",
            ]
        );
    }

    #[test]
    fn patches_catch_a_moved_target() {
        let a = frame([200, 200, 200, 255], Some((180, 130)));
        let same = frame([200, 200, 200, 255], Some((180, 130)));
        let moved = frame([200, 200, 200, 255], Some((10, 10)));
        let step = click(500.0, 500.0);
        assert!(patch_matches(&a, &a, &step));
        assert!(patch_matches(&a, &same, &step));
        assert!(!patch_matches(&a, &moved, &step));
        // Outside the click patch, changes don't matter.
        let far = click(950.0, 950.0);
        assert!(patch_matches(&a, &moved, &far));
        assert!(!patch_matches("data:image/png;base64,AAAA", &a, &step));
    }

    #[test]
    fn reads_the_size_of_a_picture() {
        assert_eq!(size(&frame([0, 0, 0, 255], None)), Some((400, 300)));
        assert_eq!(size("data:image/png;base64,AAAA"), None);
    }

    #[test]
    fn region_marks_the_click() {
        let image = decode(&frame([0, 0, 0, 255], None)).unwrap();
        let (patch, marker) = region(&image, &click(0.0, 0.0));
        assert_eq!(patch.dimensions(), (240, 108));
        assert_eq!(marker, Some(Marker { x: 0, y: 0 }));
    }
}
