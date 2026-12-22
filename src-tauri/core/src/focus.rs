//! Who has the keyboard. It belongs to the app people are using. Flash takes
//! it only for a click in its text field or for Settings, and gives it back.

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

/// What the bar is doing when the shortcut is pressed.
#[derive(Clone, Copy, Default)]
pub struct Bar {
    pub shown: bool,
    /// A request is running.
    pub busy: bool,
    pub listening: bool,
    /// Someone is typing in it.
    pub focused: bool,
    /// "Start listening when Flash opens" is on.
    pub listens: bool,
}

/// What the shortcut does. None of these takes the keyboard.
#[derive(Debug, PartialEq)]
pub enum Press {
    Open,
    /// The person takes over from a running request.
    Pause,
    Listen,
    Hide,
}

pub fn press(bar: Bar) -> Press {
    if !bar.shown {
        Press::Open
    } else if bar.busy {
        Press::Pause
    } else if bar.listens && !bar.listening && !bar.focused {
        // The bar stays after a request. The shortcut means "I want to talk".
        Press::Listen
    } else {
        Press::Hide
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_opens_and_hides_without_the_keyboard() {
        let shown = Bar {
            shown: true,
            ..Bar::default()
        };
        assert_eq!(press(Bar::default()), Press::Open);
        // The bar no longer has the keyboard, so that can't decide this.
        assert_eq!(press(shown), Press::Hide);
        let talks = Bar {
            listens: true,
            ..shown
        };
        assert_eq!(press(talks), Press::Listen);
        let listening = Bar {
            listening: true,
            ..talks
        };
        assert_eq!(press(listening), Press::Hide);
        let typing = Bar {
            focused: true,
            ..talks
        };
        assert_eq!(press(typing), Press::Hide);
        let busy = Bar {
            busy: true,
            ..listening
        };
        assert_eq!(press(busy), Press::Pause);
    }

    const TERMINAL: &str = "com.apple.Terminal";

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
