//! macOS input and system state. Port of the Quartz half of `app/native.js`,
//! plus the permission checks `app/permissions.js` made through Electron.
//! Events go straight to CoreGraphics: no shell or helper process on the
//! input path.

use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, EventField,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::NSNotification;
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Instant;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    fn CGEventSourceCounterForEventType(state: i32, event_type: u32) -> u32;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    // The non-variadic form; core-graphics doesn't wrap scroll events.
    fn CGEventCreateScrollWheelEvent2(
        source: *const c_void,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> *mut c_void;
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CFRelease(object: *const c_void);
}

const SCROLL_PIXEL: u32 = 0;
const TAP_HID: u32 = 0;

const HID_STATE: i32 = 1;
const KEY_DOWN: u32 = 10;
/// Left, right and other mouse buttons going down.
const BUTTONS_DOWN: [u32; 3] = [1, 3, 25];

fn source() -> Result<CGEventSource, String> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|_| "macOS refused to create input events.".to_string())
}

fn post(event: Result<CGEvent, ()>) -> Result<(), String> {
    let event = event.map_err(|_| "macOS refused to create input events.".to_string())?;
    event.post(CGEventTapLocation::HID);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub fn screen_allowed() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Shows macOS's own prompt the first time; afterwards it only reports.
pub fn request_screen() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

/// When Flash itself last sent a key.
static SENT: Mutex<Option<Instant>> = Mutex::new(None);

fn sending_key() {
    *SENT.lock().unwrap() = Some(Instant::now());
}

/// The person pressed a key in the last 32 ms. Keys from Flash don't count.
pub fn typing() -> bool {
    let sent = SENT.lock().unwrap().map(|at| at.elapsed());
    flash_core::focus::person_typed(since_key(), sent)
}

/// Key and mouse button presses since the Mac started, also those macOS keeps
/// from apps. Only how many, never which. Modifier keys don't count.
pub fn presses() -> u64 {
    std::iter::once(KEY_DOWN)
        .chain(BUTTONS_DOWN)
        .map(|kind| u64::from(unsafe { CGEventSourceCounterForEventType(HID_STATE, kind) }))
        .sum()
}

/// Time since any key but a modifier went down.
pub fn since_key() -> std::time::Duration {
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(HID_STATE, KEY_DOWN) };
    std::time::Duration::try_from_secs_f64(seconds).unwrap_or(std::time::Duration::MAX)
}

/// A mouse button is held: never click in the middle of a drag.
pub fn pressing() -> bool {
    (0..3).any(|button| unsafe { CGEventSourceButtonState(HID_STATE, button) })
}

pub fn cursor() -> Result<Point, String> {
    let event = CGEvent::new(source()?).map_err(|_| "Can't read the pointer.".to_string())?;
    let p = event.location();
    Ok(Point { x: p.x, y: p.y })
}

pub fn move_to(p: Point) -> Result<(), String> {
    post(CGEvent::new_mouse_event(
        source()?,
        CGEventType::MouseMoved,
        CGPoint::new(p.x, p.y),
        CGMouseButton::Left,
    ))
}

pub fn click(p: Point, right: bool, count: i64) -> Result<(), String> {
    let (down, up, button) = if right {
        (
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGMouseButton::Right,
        )
    } else {
        (
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGMouseButton::Left,
        )
    };
    for i in 1..=count {
        for kind in [down, up] {
            let event = CGEvent::new_mouse_event(source()?, kind, CGPoint::new(p.x, p.y), button)
                .map_err(|_| "macOS refused to create input events.".to_string())?;
            event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i);
            event.post(CGEventTapLocation::HID);
        }
    }
    Ok(())
}

pub fn scroll(dy: i32) -> Result<(), String> {
    // SAFETY: a null source is allowed; the event is released after posting.
    unsafe {
        let event = CGEventCreateScrollWheelEvent2(std::ptr::null(), SCROLL_PIXEL, 1, -dy, 0, 0);
        if event.is_null() {
            return Err("macOS refused to create input events.".into());
        }
        CGEventPost(TAP_HID, event);
        CFRelease(event);
    }
    Ok(())
}

fn key(code: CGKeyCode, down: bool, flags: CGEventFlags) -> Result<(), String> {
    let event = CGEvent::new_keyboard_event(source()?, code, down)
        .map_err(|_| "macOS refused to create input events.".to_string())?;
    event.set_flags(flags);
    event.post(CGEventTapLocation::HID);
    sending_key();
    Ok(())
}

/// Type literal text as Unicode, a few characters per event.
pub fn type_text(value: &str) -> Result<(), String> {
    let chars: Vec<char> = value.chars().collect();
    for chunk in chars.chunks(12) {
        let text: String = chunk.iter().collect();
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(source()?, 0, down)
                .map_err(|_| "macOS refused to create input events.".to_string())?;
            event.set_flags(CGEventFlags::empty());
            event.set_string(&text);
            event.post(CGEventTapLocation::HID);
            sending_key();
        }
    }
    Ok(())
}

fn key_code(name: &str) -> Option<CGKeyCode> {
    const LETTERS: [CGKeyCode; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [CGKeyCode; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Some(LETTERS[(c as u8 - b'a') as usize]);
        }
        if c.is_ascii_digit() {
            return Some(DIGITS[(c as u8 - b'0') as usize]);
        }
    }
    Some(match name {
        "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "escape" => 53,
        "backspace" => 51,
        "delete" => 117,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "primary" | "meta" => 55,
        "ctrl" => 59,
        "shift" => 56,
        "alt" => 58,
        "-" => 27,
        "=" => 24,
        "," => 43,
        "." => 47,
        "/" => 44,
        "[" => 33,
        "]" => 30,
        _ => return None,
    })
}

fn modifier(name: &str) -> Option<CGEventFlags> {
    Some(match name {
        "primary" | "meta" => CGEventFlags::CGEventFlagCommand,
        "shift" => CGEventFlags::CGEventFlagShift,
        "ctrl" => CGEventFlags::CGEventFlagControl,
        "alt" => CGEventFlags::CGEventFlagAlternate,
        _ => return None,
    })
}

/// Press a validated chord such as `primary+shift+t`. Every key that went down
/// comes back up, even when a later one fails.
pub fn press(chord: &str) -> Result<(), String> {
    let keys: Vec<&str> = chord.split('+').collect();
    let last = keys.len().saturating_sub(1);
    if keys.len() > 5
        || keys
            .iter()
            .enumerate()
            .any(|(i, k)| key_code(k).is_none() || (i < last && modifier(k).is_none()))
    {
        return Err("Unsupported shortcut".into());
    }
    let mut mask = CGEventFlags::empty();
    let mut held: Vec<&str> = Vec::new();
    let mut result = Ok(());
    for k in &keys {
        mask |= modifier(k).unwrap_or(CGEventFlags::empty());
        if let Err(e) = key(key_code(k).unwrap(), true, mask) {
            result = Err(e);
            break;
        }
        held.insert(0, k);
    }
    for k in held {
        mask &= !modifier(k).unwrap_or(CGEventFlags::empty());
        let _ = key(key_code(k).unwrap(), false, mask);
    }
    result
}

/// The app in front: its bundle id, name and process id.
#[derive(Debug, Clone, PartialEq)]
pub struct FrontApp {
    pub id: String,
    pub name: String,
    pub pid: i32,
}

pub fn front_app() -> Option<FrontApp> {
    describe(&*NSWorkspace::sharedWorkspace().frontmostApplication()?)
}

/// A running app by its bundle id, such as the Finder.
pub fn running(id: &str) -> Option<FrontApp> {
    let apps = NSWorkspace::sharedWorkspace().runningApplications();
    let found = apps.iter().filter_map(|app| describe(&app));
    found.into_iter().find(|app| app.id == id)
}

fn describe(app: &NSRunningApplication) -> Option<FrontApp> {
    let id = app
        .bundleIdentifier()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let name = app
        .localizedName()
        .map(|s| s.to_string())
        .unwrap_or_default();
    Some(FrontApp {
        id,
        name,
        pid: app.processIdentifier(),
    })
}

/// Calls `changed` on the main thread whenever another app comes to the front.
pub fn on_front_change(changed: impl Fn() + 'static) {
    let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| changed());
    let observer = unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidActivateApplicationNotification),
                None,
                None,
                &block,
            )
    };
    // It lasts as long as Flash does.
    std::mem::forget(observer);
}

/// Give the keyboard back to the app the person came from. False if that app
/// isn't running any more.
pub fn activate(pid: i32) -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    let apps = workspace.runningApplications();
    for app in apps.iter() {
        if app.processIdentifier() == pid {
            #[allow(deprecated)]
            app.activateWithOptions(NSApplicationActivationOptions::empty());
            return true;
        }
    }
    false
}
