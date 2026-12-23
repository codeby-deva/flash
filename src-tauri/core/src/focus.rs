//! Who has the keyboard. It belongs to the app people are using. Flash takes
//! it only for a click in its text field or for Settings, and gives it back.

use std::time::Duration;

/// What to do with the app in front when the bar opens.
#[derive(Debug, PartialEq)]
pub enum CameFrom {
    /// The person was using this app. Go back to it later.
    Remember,
    /// Flash itself is in front, or nobody is. Keep what was remembered.
    Keep,
    /// The terminal that runs a development copy. People came from there only
    /// to start Flash, so never pull it back to the front.
    Launcher,
}

/// `launcher` is the bundle id of that terminal, and None in a built app.
pub fn came_from(front: Option<(i32, &str)>, own: i32, launcher: Option<&str>) -> CameFrom {
    match front {
        None => CameFrom::Keep,
        Some((pid, _)) if pid == own => CameFrom::Keep,
        Some((_, id)) if !id.is_empty() && launcher == Some(id) => CameFrom::Launcher,
        Some(_) => CameFrom::Remember,
    }
}

/// Whether the last key came from a person. macOS counts the keys Flash sends
/// like any other, so typing for someone looked as if they took over.
/// `key` is how long ago the last key went down, `sent` when Flash last sent one.
pub fn person_typed(key: Duration, sent: Option<Duration>) -> bool {
    // macOS notes a key Flash sent a moment later.
    const LATE: Duration = Duration::from_millis(8);
    key < Duration::from_millis(32) && sent.is_none_or(|sent| key + LATE < sent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TERMINAL: &str = "com.apple.Terminal";

    #[test]
    fn flash_typing_is_not_a_person_typing() {
        let ms = Duration::from_millis;
        assert!(person_typed(ms(5), None));
        assert!(!person_typed(ms(40), None));
        // Flash sent that key itself, and macOS noted it a little later.
        assert!(!person_typed(ms(12), Some(ms(12))));
        assert!(!person_typed(ms(9), Some(ms(12))));
        // A person pressed one after Flash did, or long after.
        assert!(person_typed(ms(1), Some(ms(12))));
        assert!(person_typed(ms(5), Some(ms(9000))));
    }

    #[test]
    fn the_terminal_that_started_flash_is_not_where_people_came_from() {
        let dev = Some(TERMINAL);
        assert_eq!(came_from(Some((2, TERMINAL)), 1, dev), CameFrom::Launcher);
        assert_eq!(
            came_from(Some((3, "com.apple.Notes")), 1, dev),
            CameFrom::Remember
        );
        // In a built app a terminal is an app like any other.
        assert_eq!(came_from(Some((2, TERMINAL)), 1, None), CameFrom::Remember);
    }

    #[test]
    fn flash_never_goes_back_to_itself() {
        assert_eq!(came_from(Some((1, "app.flash")), 1, None), CameFrom::Keep);
        assert_eq!(came_from(None, 1, None), CameFrom::Keep);
        // An app without an id is still an app.
        assert_eq!(came_from(Some((4, "")), 1, Some("")), CameFrom::Remember);
    }
}
