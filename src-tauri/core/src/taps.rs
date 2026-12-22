//! Shortcuts made only of modifier keys, such as fn, or Control and Option
//! together. They fire when the keys are pressed and let go quickly, with no
//! other key in between, so holding ⌘ for ⌘C never opens Flash.

use std::time::{Duration, Instant};

pub const SHIFT: u8 = 1;
pub const CONTROL: u8 = 2;
pub const OPTION: u8 = 4;
pub const COMMAND: u8 = 8;
pub const FN: u8 = 16;

/// The names used in settings, in the order they are written.
const NAMES: [(u8, &str); 5] = [
    (FN, "Fn"),
    (COMMAND, "Command"),
    (CONTROL, "Control"),
    (OPTION, "Alt"),
    (SHIFT, "Shift"),
];

/// Longer than this is holding a key, not tapping it.
const LONGEST: Duration = Duration::from_millis(500);

/// A modifier pressed this soon after another key is part of typing, such as
/// Shift for a capital letter, never a shortcut.
/// People pause while they type, so this is generous.
const TYPING: Duration = Duration::from_millis(1500);
/// The same in Flash's own windows, where a tap closes the bar.
const TYPING_HERE: Duration = Duration::from_millis(400);

/// What the keyboard and mouse themselves report. macOS doesn't show apps
/// every key: ⌘Tab, its own shortcuts and password fields stay hidden, and
/// would otherwise look like a tap of ⌘ alone.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    /// Key and mouse button presses so far.
    pub presses: u64,
    /// Time since the last key press, apart from modifiers.
    pub last_key: Duration,
    /// One of Flash's windows has the keyboard.
    pub own: bool,
}

/// The keys of a modifier-only shortcut, such as "Fn" or "Control+Alt".
/// None when it has any other key, or only Shift, which would steal typing.
pub fn parse(shortcut: &str) -> Option<u8> {
    let mut mask = 0;
    for part in shortcut.split('+') {
        let bit = match part {
            "Fn" => FN,
            "Command" | "Super" | "Cmd" => COMMAND,
            "Control" | "Ctrl" => CONTROL,
            "Alt" | "Option" => OPTION,
            "Shift" => SHIFT,
            _ => return None,
        };
        if mask & bit != 0 {
            return None;
        }
        mask |= bit;
    }
    (mask & !SHIFT != 0).then_some(mask)
}

/// Writes a set of keys the way settings stores them.
pub fn name(mask: u8) -> String {
    NAMES
        .iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join("+")
}

/// Follows the modifier keys as they go down and up.
#[derive(Default)]
pub struct Taps {
    since: Option<Instant>,
    /// Every key held since the first went down.
    peak: u8,
    /// No other key was pressed meanwhile.
    clean: bool,
    /// When another key last went down.
    typed: Option<Instant>,
    /// Presses when the first modifier went down.
    presses: u64,
}

impl Taps {
    /// Another key was pressed.
    pub fn key(&mut self, now: Instant) {
        self.clean = false;
        self.typed = Some(now);
    }

    /// The modifiers held now. Returns the keys of a completed tap.
    pub fn flags(&mut self, held: u8, now: Instant, seen: Seen) -> Option<u8> {
        if held != 0 {
            if self.since.is_none() {
                self.since = Some(now);
                self.peak = 0;
                self.presses = seen.presses;
                let typing = if seen.own { TYPING_HERE } else { TYPING };
                self.clean = seen.last_key >= typing
                    && self
                        .typed
                        .is_none_or(|t| now.saturating_duration_since(t) >= typing);
            }
            self.peak |= held;
            return None;
        }
        let since = self.since.take()?;
        let quick = now.saturating_duration_since(since) <= LONGEST;
        let alone = self.clean && self.presses == seen.presses;
        (alone && quick && self.peak != 0).then_some(self.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Seen = Seen {
        presses: 7,
        last_key: Duration::from_secs(60),
        own: false,
    };

    #[test]
    fn only_modifier_shortcuts_parse() {
        assert_eq!(parse("Fn"), Some(FN));
        assert_eq!(parse("Control+Alt"), Some(CONTROL | OPTION));
        assert_eq!(parse("Command"), Some(COMMAND));
        assert_eq!(parse("Shift+Command"), Some(SHIFT | COMMAND));
        assert_eq!(parse("Shift"), None);
        assert_eq!(parse("Control+Space"), None);
        assert_eq!(parse("Control+Control"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn names_round_trip() {
        for mask in 1..32u8 {
            if mask == SHIFT {
                continue;
            }
            assert_eq!(parse(&name(mask)), Some(mask), "{}", name(mask));
        }
        assert_eq!(name(CONTROL | OPTION), "Control+Alt");
        assert_eq!(name(FN), "Fn");
    }

    #[test]
    fn a_quick_tap_fires() {
        let mut t = Taps::default();
        let start = Instant::now();
        assert_eq!(t.flags(FN, start, QUIET), None);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(150), QUIET),
            Some(FN)
        );
        // Letting go again is nothing.
        assert_eq!(t.flags(0, start + Duration::from_millis(200), QUIET), None);
    }

    #[test]
    fn keys_pressed_together_count_together() {
        let mut t = Taps::default();
        let start = Instant::now();
        t.flags(CONTROL, start, QUIET);
        t.flags(CONTROL | OPTION, start + Duration::from_millis(40), QUIET);
        t.flags(OPTION, start + Duration::from_millis(120), QUIET);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(160), QUIET),
            Some(CONTROL | OPTION)
        );
    }

    #[test]
    fn another_key_or_a_long_hold_cancels() {
        let mut t = Taps::default();
        let start = Instant::now();
        t.flags(COMMAND, start, QUIET);
        t.key(start + Duration::from_millis(50)); // ⌘C
        assert_eq!(t.flags(0, start + Duration::from_millis(100), QUIET), None);
        t.flags(COMMAND, start + Duration::from_secs(1), QUIET);
        assert_eq!(t.flags(0, start + Duration::from_secs(3), QUIET), None);
        // The next clean tap works again.
        t.flags(COMMAND, start + Duration::from_secs(4), QUIET);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(4100), QUIET),
            Some(COMMAND)
        );
    }

    #[test]
    fn a_key_long_before_the_modifiers_doesnt_count() {
        let mut t = Taps::default();
        let start = Instant::now();
        t.key(start);
        t.flags(FN, start + Duration::from_secs(2), QUIET);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(2100), QUIET),
            Some(FN)
        );
    }

    #[test]
    fn keys_that_macos_hides_cancel_too() {
        let mut t = Taps::default();
        let start = Instant::now();
        // ⌘Tab, ⌘-click or a password field: only the count shows it.
        t.flags(COMMAND, start, QUIET);
        let more = Seen {
            presses: 8,
            ..QUIET
        };
        assert_eq!(t.flags(0, start + Duration::from_millis(150), more), None);
        // Tab came so fast that it was already counted.
        let fast = Seen {
            last_key: Duration::from_millis(5),
            ..more
        };
        t.flags(COMMAND, start + Duration::from_secs(2), fast);
        assert_eq!(t.flags(0, start + Duration::from_millis(2100), more), None);
    }

    #[test]
    fn a_short_pause_in_typing_is_still_typing() {
        let mut t = Taps::default();
        let start = Instant::now();
        t.key(start);
        t.flags(OPTION, start + Duration::from_millis(900), QUIET);
        assert_eq!(t.flags(0, start + Duration::from_secs(1), QUIET), None);
        // In Flash itself a tap closes the bar, also soon after typing.
        let own = Seen { own: true, ..QUIET };
        t.key(start + Duration::from_secs(5));
        t.flags(OPTION, start + Duration::from_millis(5600), own);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(5700), own),
            Some(OPTION)
        );
    }

    #[test]
    fn modifiers_while_typing_never_fire() {
        let mut t = Taps::default();
        let start = Instant::now();
        // "aB": Shift goes down right after a letter, and up again before
        // the next one.
        t.key(start);
        t.flags(SHIFT | FN, start + Duration::from_millis(90), QUIET);
        assert_eq!(t.flags(0, start + Duration::from_millis(160), QUIET), None);
        t.key(start + Duration::from_millis(200));
        t.flags(FN, start + Duration::from_millis(300), QUIET);
        assert_eq!(t.flags(0, start + Duration::from_millis(350), QUIET), None);
        // A pause, then a real tap.
        t.flags(FN, start + Duration::from_millis(2000), QUIET);
        assert_eq!(
            t.flags(0, start + Duration::from_millis(2100), QUIET),
            Some(FN)
        );
    }
}
