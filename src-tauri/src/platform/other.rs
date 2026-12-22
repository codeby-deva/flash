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
pub fn click(_: Point, _: bool, _: i64) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn scroll(_: i32) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn type_text(_: &str) -> Result<(), String> {
    Err(NOT_YET.into())
}
pub fn press(_: &str) -> Result<(), String> {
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
