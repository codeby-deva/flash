//! Placeholder for Windows and Linux, which aren't ported yet.

const NOT_YET: &str = "Desktop control on this system isn't in the Rust build yet.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrontApp {
    pub id: String,
    pub name: String,
    pub pid: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum To {
    Screen,
    App(i32, Option<u32>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenWindow {
    pub number: u32,
    pub pid: i32,
    pub layer: i64,
    pub rect: flash_core::controls::Rect,
}

pub fn windows() -> Vec<ScreenWindow> {
    Vec::new()
}
pub fn enter_down() -> bool {
    false
}
pub fn apps() -> Vec<FrontApp> {
    Vec::new()
}
pub fn command_held() -> bool {
    false
}
pub fn named(_: &str) -> Option<FrontApp> {
    None
}
pub fn browser() -> Option<FrontApp> {
    None
}
pub fn locale() -> String {
    std::env::var("LANG").unwrap_or_default()
}
pub fn app(_: i32) -> Option<FrontApp> {
    None
}

/// Nothing is read from other apps here yet.
pub mod ax {
    use super::Point;
    use flash_core::controls::{Control, Rect};
    use flash_core::secrets::Why;
    use std::time::Duration;

    #[derive(Clone, PartialEq)]
    pub struct Element;
    impl Element {
        pub fn press(&self) -> Pressed {
            Pressed::No
        }
        pub fn focus(&self) -> bool {
            false
        }
        pub fn text(&self) -> Option<String> {
            None
        }
        pub fn set_text(&self, _: &str) -> bool {
            false
        }
        pub fn state(&self) -> Option<i64> {
            None
        }
        pub fn scroll_to(&self) -> bool {
            false
        }
        pub fn pid(&self) -> i32 {
            0
        }
    }
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Pressed {
        Sent,
        No,
        Gone,
    }
    #[derive(Clone)]
    pub struct Item {
        pub control: Control,
        pub element: Element,
    }
    #[derive(Default)]
    pub struct Scan {
        pub items: Vec<Item>,
        pub secrets: Vec<(Rect, Why)>,
        pub texts: Vec<String>,
        pub progress: bool,
        pub complete: bool,
    }
    #[derive(Clone, Copy, PartialEq)]
    pub enum Want {
        Controls,
        Fields,
        Secrets,
        Texts,
    }
    #[derive(Clone)]
    pub struct Field {
        pub element: Element,
        pub name: String,
        pub secure: bool,
    }
    pub fn scan(_: i32, _: Rect, _: Want, _: Duration) -> Scan {
        Scan::default()
    }
    pub fn page(_: i32, _: Rect, _: Duration) -> flash_core::page::Page {
        Default::default()
    }
    pub fn beyond(_: i32, _: Rect, _: Duration) -> Vec<Item> {
        Vec::new()
    }
    pub fn web(_: i32, _: Duration) -> flash_core::page::Web {
        Default::default()
    }
    pub fn wake(_: i32) {}
    pub fn at(_: Option<i32>, _: Point) -> Option<Item> {
        None
    }
    pub fn still(_: &Item) -> bool {
        false
    }
    pub fn owner_at(_: Point) -> Option<i32> {
        None
    }
    pub fn field_at(_: Option<i32>, _: Point) -> Option<Field> {
        None
    }
    pub fn focused(_: i32) -> Option<Field> {
        None
    }
}

pub fn trusted() -> bool {
    false
}
pub fn screen_allowed() -> bool {
    true
}
pub fn request_screen() -> bool {
    true
}
pub fn typing() -> bool {
    false
}
pub fn pressing() -> bool {
    false
}
pub fn cursor() -> Result<Point, String> {
    Err(NOT_YET.into())
}
pub fn move_to(_: Point) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn click(_: Point, _: bool, _: i64, _: To) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn scroll(_: i32, _: Option<Point>, _: To) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn type_text(_: &str, _: To) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn press(_: &str, _: To) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn front_app() -> Option<FrontApp> {
    None
}
pub fn running(_: &str) -> Option<FrontApp> {
    None
}
pub fn activate(_: i32) -> bool {
    false
}
pub fn presses() -> u64 {
    0
}
pub fn since_key() -> std::time::Duration {
    std::time::Duration::MAX
}
pub fn on_front_change(_: impl Fn() + 'static) {}
