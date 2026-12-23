//! Where a place in a picture is. Flash itself counts from 0 to 1000 across
//! the screen. Some models point better in the picture's own pixels.

use regex::Regex;
use std::sync::OnceLock;

/// How a model names places.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// From 0 to 1000 on each axis.
    Thousand,
    /// Pixels of a picture this wide and high, as the model sees it.
    Pixels(u32, u32),
}

impl Scale {
    pub fn pixels(self) -> bool {
        matches!(self, Scale::Pixels(..))
    }

    /// A place Flash knows, the way the model counts it.
    pub fn from_thousandths(self, x: f64, y: f64) -> (i64, i64) {
        match self {
            Scale::Thousand => (x.round() as i64, y.round() as i64),
            Scale::Pixels(width, height) => (
                (x * f64::from(width) / 1000.0).round() as i64,
                (y * f64::from(height) / 1000.0).round() as i64,
            ),
        }
    }

    /// A place or a length across the picture, from 0 to 1000.
    pub fn across(self, v: f64) -> f64 {
        match self {
            Scale::Thousand => v,
            Scale::Pixels(width, _) => v * 1000.0 / f64::from(width),
        }
    }

    /// The same, down the picture.
    pub fn down(self, v: f64) -> f64 {
        match self {
            Scale::Thousand => v,
            Scale::Pixels(_, height) => v * 1000.0 / f64::from(height),
        }
    }
}

/// Claude points precisely in pixels and poorly from 0 to 1000. The pixels are
/// those left after its own resizing, which depends on the model.
/// https://platform.claude.com/docs/en/build-with-claude/vision-coordinates
pub fn scale(model: &str, width: u32, height: u32) -> Scale {
    static R: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (claude, version) = R.get_or_init(|| {
        (
            Regex::new(r"claude|haiku|sonnet|opus|fable|mythos").unwrap(),
            Regex::new(r"\b(\d)(?:[-. ](\d{1,2})\b)?").unwrap(),
        )
    });
    let model = model.to_lowercase();
    if width == 0 || height == 0 || !claude.is_match(&model) {
        return Scale::Thousand;
    }
    let number = |c: &regex::Captures, i| c.get(i).map_or(0, |m| m.as_str().parse().unwrap_or(0));
    let sharp = version
        .captures(&model)
        .is_none_or(|c| (number(&c, 1), number(&c, 2)) >= (4, 7));
    let (edge, tokens) = if sharp { (2576, 4784) } else { (1568, 1568) };
    let (width, height) = resized(width, height, edge, tokens);
    Scale::Pixels(width, height)
}

/// The largest size with the same shape that fits Claude's limits.
fn resized(width: u32, height: u32, edge: u32, tokens: u32) -> (u32, u32) {
    let fits = |w: u32, h: u32| {
        let (w, h) = (w.div_ceil(28), h.div_ceil(28));
        w * 28 <= edge && h * 28 <= edge && w * h <= tokens
    };
    if fits(width, height) {
        return (width, height);
    }
    if height > width {
        let (h, w) = resized(height, width, edge, tokens);
        return (w, h);
    }
    let aspect = f64::from(width) / f64::from(height);
    let other = |w: u32| ((f64::from(w) / aspect).round_ties_even() as u32).max(1);
    let (mut low, mut high) = (1, width);
    while low + 1 < high {
        let middle = (low + high) / 2;
        if fits(middle, other(middle)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low, other(low))
}

/// A place from 0 to 1000 across a screen, on a window that covers it. macOS
/// may put that window a little lower or make it smaller than the screen.
/// Both are given as where they start and how long they are.
pub fn onto(place: f64, screen: (f64, f64), window: (f64, f64)) -> f64 {
    (screen.0 + place * screen.1 / 1000.0 - window.0) * 1000.0 / window.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_points_in_pixels() {
        for model in ["claude-haiku-5-5", "Haiku 5.5", "anthropic/claude-opus-4.7"] {
            assert_eq!(scale(model, 1512, 982), Scale::Pixels(1512, 982), "{model}");
        }
        assert_eq!(scale("gpt-5.5", 1512, 982), Scale::Thousand);
        assert_eq!(scale("arena-auto", 1512, 982), Scale::Thousand);
    }

    #[test]
    fn older_claude_models_see_a_smaller_picture() {
        // The example in Claude's documentation.
        for model in [
            "claude-haiku-4-5-20251001",
            "claude-sonnet-4-20250514",
            "claude-3-5-sonnet",
        ] {
            assert_eq!(
                scale(model, 1920, 1080),
                Scale::Pixels(1456, 819),
                "{model}"
            );
        }
        assert_eq!(resized(1075, 1520, 1568, 1568), (924, 1307));
    }

    #[test]
    fn a_pixel_is_the_same_place_on_the_screen() {
        let s = Scale::Pixels(1512, 982);
        assert_eq!((s.across(756.0), s.down(491.0)), (500.0, 500.0));
        // Back on a screen of that size it is the same point again.
        assert_eq!((s.across(333.0) * 1512.0 / 1000.0).round(), 333.0);
    }

    #[test]
    fn marks_stay_put_when_the_window_moved() {
        assert_eq!(onto(500.0, (0.0, 900.0), (0.0, 900.0)), 500.0);
        // Pushed 25 points down, below the menu bar.
        let y = onto(500.0, (0.0, 900.0), (25.0, 875.0));
        assert!((25.0 + y * 875.0 / 1000.0 - 450.0).abs() < 1e-9);
    }
}
