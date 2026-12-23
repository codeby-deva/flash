//! What gets covered in a picture before it leaves this computer: password
//! fields, card numbers, sign-in codes and keys. Finding them happens here, in
//! text macOS gives Flash. That text goes nowhere else.

use crate::controls::Rect;
use image::{Rgb, RgbImage};
use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

/// Digits that pass the check every card number has.
fn card(digits: &str) -> bool {
    let n: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&n.len()) || n.iter().all(|d| *d == n[0]) {
        return false;
    }
    let sum: u32 = n
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| match (i % 2, d * 2) {
            (0, _) => *d,
            (_, twice) if twice > 9 => twice - 9,
            (_, twice) => twice,
        })
        .sum();
    sum % 10 == 0
}

/// Where a text has something nobody should see, in bytes.
pub fn find(text: &str) -> Vec<Range<usize>> {
    static R: OnceLock<(Regex, Regex, Regex, Regex)> = OnceLock::new();
    let (numbers, before, after, keys) = R.get_or_init(|| {
        (
            Regex::new(r"\d(?:[ \u{00A0}-]?\d){12,18}").unwrap(),
            // “Your code is 123 456”, “G-123456”, “Código: 1234”
            Regex::new(r"(?i)(?:\b(?:code|otp|passcode|pin|cvv2?|cvc|security number|código|codigo|clave|contraseña)\b[^\d\n]{0,40}|\bG-)(\d(?:[ -]?\d){2,9})\b").unwrap(),
            // “123456 is your code”
            Regex::new(r"(?i)\b(\d(?:[ -]?\d){3,7})\b (?:is your|es tu|es su)\b").unwrap(),
            Regex::new(r"\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_\w{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{30,}|eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_.-]+)|-----BEGIN [A-Z ]*PRIVATE KEY-----").unwrap(),
        )
    });
    let mut found: Vec<Range<usize>> = numbers
        .find_iter(text)
        .filter(|m| card(m.as_str()))
        .map(|m| m.range())
        .chain(
            before
                .captures_iter(text)
                .chain(after.captures_iter(text))
                .filter_map(|c| c.get(1).map(|m| m.range())),
        )
        .chain(keys.find_iter(text).map(|m| m.range()))
        .collect();
    found.sort_by_key(|r| (r.start, r.end));
    found.dedup();
    found
}

/// macOS counts text in UTF-16 units.
pub fn utf16(text: &str, range: &Range<usize>) -> (usize, usize) {
    (
        text[..range.start].encode_utf16().count(),
        text[range.clone()].encode_utf16().count(),
    )
}

/// A field that holds a secret by its name, even when it isn't a password field.
pub fn private_field(name: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)\b(?:password|passcode|passphrase|cvv2?|cvc|security code|card number|credit card|social security|ssn|iban|one[- ]time code|verification code|recovery key|seed phrase|contraseña|clave|código de seguridad|número de (?:la )?tarjeta)\b").unwrap()
    })
    .is_match(name)
}

/// Why part of a picture is covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// A password field, or another field for secrets.
    Password,
    /// A card number, a code or a key in ordinary text.
    Number,
    /// An app the person keeps private, or one that isn't part of this request.
    App,
}

/// Paint over an area. A little larger than the text, so no edge of it shows.
pub fn cover(image: &mut RgbImage, screen: Rect, area: Rect) {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 || screen.w <= 0.0 || screen.h <= 0.0 {
        return;
    }
    let (sx, sy) = (f64::from(width) / screen.w, f64::from(height) / screen.h);
    let edge = 2.0;
    let clamp = |v: f64, max: u32| v.clamp(0.0, f64::from(max)) as u32;
    let left = clamp(((area.x - screen.x - edge) * sx).floor(), width);
    let top = clamp(((area.y - screen.y - edge) * sy).floor(), height);
    let right = clamp(((area.x - screen.x + area.w + edge) * sx).ceil(), width);
    let bottom = clamp(((area.y - screen.y + area.h + edge) * sy).ceil(), height);
    for y in top..bottom {
        for x in left..right {
            image.put_pixel(x, y, Rgb([0, 0, 0]));
        }
    }
}

/// One window on the screen, front to back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub rect: Rect,
    pub hidden: bool,
}

/// Paint over the windows that stay private, but not over what's in front of
/// them. `windows` starts with the one in front.
pub fn cover_windows(image: &mut RgbImage, screen: Rect, windows: &[Window]) {
    if !windows.iter().any(|w| w.hidden) || screen.w <= 0.0 || screen.h <= 0.0 {
        return;
    }
    let (width, height) = image.dimensions();
    let (sx, sy) = (screen.w / f64::from(width), screen.h / f64::from(height));
    for y in 0..height {
        let py = screen.y + (f64::from(y) + 0.5) * sy;
        // Only the windows this line crosses.
        let row: Vec<&Window> = windows
            .iter()
            .filter(|w| py >= w.rect.y && py < w.rect.y + w.rect.h)
            .collect();
        if !row.iter().any(|w| w.hidden) {
            continue;
        }
        for x in 0..width {
            let px = screen.x + (f64::from(x) + 0.5) * sx;
            if row
                .iter()
                .find(|w| px >= w.rect.x && px < w.rect.x + w.rect.w)
                .is_some_and(|w| w.hidden)
            {
                image.put_pixel(x, y, Rgb([0, 0, 0]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets(text: &str) -> Vec<&str> {
        find(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn finds_cards_codes_and_keys() {
        assert_eq!(
            secrets("Card 4242 4242 4242 4242 ok"),
            ["4242 4242 4242 4242"]
        );
        assert_eq!(secrets("Your code is 123 456."), ["123 456"]);
        assert_eq!(secrets("Tu código: 8841"), ["8841"]);
        assert_eq!(secrets("G-551233 is your Google code"), ["551233"]);
        assert_eq!(secrets("551233 is your code"), ["551233"]);
        assert_eq!(
            secrets("key sk-abcdefghijklmnop1234 end"),
            ["sk-abcdefghijklmnop1234"]
        );
    }

    #[test]
    fn leaves_ordinary_numbers_alone() {
        for text in [
            "Order 4242 4242 4242 4241",
            "Call 600 123 123",
            "Total 1,234.56",
            "0000 0000 0000 0000",
            "2026-12-23 14:05",
            "Zip 28013",
        ] {
            assert!(secrets(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn counts_as_macos_does() {
        let text = "🔑 código 123456";
        let range = find(text).remove(0);
        // The key takes two units there and four bytes here.
        assert_eq!(utf16(text, &range), (10, 6));
    }

    #[test]
    fn names_of_private_fields() {
        for name in ["Card number", "CVV", "Contraseña", "Número de tarjeta"] {
            assert!(private_field(name), "{name}");
        }
        for name in ["Name", "Search", "Pinned notes"] {
            assert!(!private_field(name), "{name}");
        }
    }

    #[test]
    fn covers_the_whole_field_and_nothing_else() {
        let mut image = RgbImage::from_pixel(200, 100, Rgb([255, 255, 255]));
        let screen = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 200.0,
        };
        let field = Rect {
            x: 100.0,
            y: 40.0,
            w: 80.0,
            h: 20.0,
        };
        cover(&mut image, screen, field);
        for (x, y) in [(50, 20), (89, 29), (70, 25)] {
            assert_eq!(image.get_pixel(x, y).0, [0, 0, 0], "{x},{y}");
        }
        for (x, y) in [(47, 25), (92, 25), (70, 17), (70, 32)] {
            assert_eq!(image.get_pixel(x, y).0, [255, 255, 255], "{x},{y}");
        }
        // Partly or fully off the screen is fine.
        let off = Rect {
            x: -50.0,
            y: 190.0,
            w: 60.0,
            h: 900.0,
        };
        cover(&mut image, screen, off);
        assert_eq!(image.get_pixel(2, 99).0, [0, 0, 0]);
    }

    #[test]
    fn a_private_window_is_covered_where_it_shows() {
        let mut image = RgbImage::from_pixel(100, 100, Rgb([255, 255, 255]));
        let area = |x, y, w, h| Rect { x, y, w, h };
        let windows = [
            Window {
                rect: area(0.0, 0.0, 50.0, 50.0),
                hidden: false,
            },
            Window {
                rect: area(25.0, 25.0, 50.0, 50.0),
                hidden: true,
            },
            Window {
                rect: area(0.0, 0.0, 100.0, 100.0),
                hidden: false,
            },
        ];
        cover_windows(&mut image, area(0.0, 0.0, 100.0, 100.0), &windows);
        // Covered by the window in front, so it isn't private there.
        assert_eq!(image.get_pixel(30, 30).0, [255, 255, 255]);
        assert_eq!(image.get_pixel(60, 60).0, [0, 0, 0]);
        assert_eq!(image.get_pixel(90, 90).0, [255, 255, 255]);
    }
}
