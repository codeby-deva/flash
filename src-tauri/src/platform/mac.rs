//! macOS input and system state. Port of the Quartz half of `app/native.js`,
//! plus the permission checks `app/permissions.js` made through Electron.
//! Events go straight to CoreGraphics: no shell or helper process on the
//! input path.

pub mod ax;

use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
    NSWorkspace, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSLocale, NSNotification, NSString, NSURL};
use std::sync::Mutex;
use std::time::Instant;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    fn CGEventSourceCounterForEventType(state: i32, event_type: u32) -> u32;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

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

/// Who gets the input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum To {
    /// The screen, like a mouse and keyboard do: whatever is in front.
    Screen,
    /// One app, even while another one is in front. The person's own pointer
    /// and keyboard aren't used. With the window's number for a click.
    App(i32, Option<u32>),
}

/// Fields that say which window an event is for. WindowServer fills them in for
/// real input. The last one has no public name.
const WINDOW_FIELDS: [u32; 3] = [91, 92, 51];

fn deliver(event: &CGEvent, to: To) {
    match to {
        To::Screen => event.post(CGEventTapLocation::HID),
        To::App(pid, window) => {
            for field in WINDOW_FIELDS {
                if let Some(window) = window {
                    event.set_integer_value_field(field, i64::from(window));
                }
            }
            event.post_to_pid(pid);
        }
    }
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

/// Keys for one app don't count as keys on the keyboard, so they never look
/// like somebody typing.
fn sent_key(to: To) {
    if to == To::Screen {
        *SENT.lock().unwrap() = Some(Instant::now());
    }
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

pub fn click(p: Point, right: bool, count: i64, to: To) -> Result<(), String> {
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
            deliver(&event, to);
        }
    }
    Ok(())
}

/// Scroll what's at `p`, or under the pointer.
pub fn scroll(dy: i32, p: Option<Point>, to: To) -> Result<(), String> {
    let event = CGEvent::new_scroll_event(source()?, ScrollEventUnit::PIXEL, 1, -dy, 0, 0)
        .map_err(|_| "macOS refused to create input events.".to_string())?;
    if let Some(p) = p {
        event.set_location(CGPoint::new(p.x, p.y));
    }
    deliver(&event, to);
    Ok(())
}

fn key(code: CGKeyCode, down: bool, flags: CGEventFlags, to: To) -> Result<(), String> {
    let event = CGEvent::new_keyboard_event(source()?, code, down)
        .map_err(|_| "macOS refused to create input events.".to_string())?;
    event.set_flags(flags);
    deliver(&event, to);
    sent_key(to);
    Ok(())
}

/// Type literal text as Unicode, a few characters per event.
pub fn type_text(value: &str, to: To) -> Result<(), String> {
    let chars: Vec<char> = value.chars().collect();
    for chunk in chars.chunks(12) {
        let text: String = chunk.iter().collect();
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(source()?, 0, down)
                .map_err(|_| "macOS refused to create input events.".to_string())?;
            event.set_flags(CGEventFlags::empty());
            event.set_string(&text);
            deliver(&event, to);
            sent_key(to);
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
pub fn press(chord: &str, to: To) -> Result<(), String> {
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
        if let Err(e) = key(key_code(k).unwrap(), true, mask, to) {
            result = Err(e);
            break;
        }
        held.insert(0, k);
    }
    for k in held {
        mask &= !modifier(k).unwrap_or(CGEventFlags::empty());
        let _ = key(key_code(k).unwrap(), false, mask, to);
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

/// Command is down, as on the way to another app.
pub fn command_held() -> bool {
    let flags = unsafe { CGEventSourceFlagsState(HID_STATE) };
    flags & CGEventFlags::CGEventFlagCommand.bits() != 0
}

/// Return or Enter is down. Only used while someone shows Flash a task.
pub fn enter_down() -> bool {
    [36, 76]
        .into_iter()
        .any(|key| unsafe { CGEventSourceKeyState(HID_STATE, key) })
}

/// Apps with a Dock icon that are running now, by name.
pub fn apps() -> Vec<FrontApp> {
    let own = std::process::id() as i32;
    let mut list: Vec<FrontApp> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .filter_map(|app| describe(&app))
        .filter(|app| app.pid != own && !app.id.is_empty())
        .collect();
    list.sort_by_key(|app| app.name.to_lowercase());
    list.dedup_by(|a, b| a.id == b.id);
    list
}

/// A running app by the name on its icon.
pub fn named(name: &str) -> Option<FrontApp> {
    let apps = NSWorkspace::sharedWorkspace().runningApplications();
    let wanted = name.trim_end_matches(".app");
    // Some call themselves something else than their file, such as “Code”.
    let file = format!("/{wanted}.app");
    let found = apps
        .iter()
        .find(|app| {
            app.localizedName().is_some_and(|n| n.to_string() == wanted)
                || app
                    .bundleURL()
                    .and_then(|url| url.path())
                    .is_some_and(|path| path.to_string().trim_end_matches('/').ends_with(&file))
        })
        .and_then(|app| describe(&app));
    found
}

/// The app that opens websites, if it's running.
pub fn browser() -> Option<FrontApp> {
    let address = NSURL::URLWithString(&NSString::from_str("https://example.com"))?;
    let place = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&address)?;
    let apps = NSWorkspace::sharedWorkspace().runningApplications();
    let found = apps
        .iter()
        .find(|app| {
            app.bundleURL()
                .is_some_and(|url| url.path() == place.path())
        })
        .and_then(|app| describe(&app));
    found
}

/// The languages this Mac is set to, the first one first.
pub fn locale() -> String {
    NSLocale::preferredLanguages()
        .iter()
        .next()
        .map(|l| l.to_string())
        .unwrap_or_default()
}

/// The app with this process id, if it's still running.
pub fn app(pid: i32) -> Option<FrontApp> {
    describe(&*NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?)
}

/// A window on the screen that belongs to another app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenWindow {
    pub number: u32,
    pub pid: i32,
    /// 0 for ordinary windows. Menus, the Dock and the menu bar are higher.
    pub layer: i64,
    pub rect: flash_core::controls::Rect,
}

/// The windows on the screen, front to back, without Flash's own.
pub fn windows() -> Vec<ScreenWindow> {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_graphics::geometry::CGRect;
    use core_graphics::window::*;

    // SAFETY: constants from the system.
    let [owner, number, layer, bounds] = unsafe {
        [
            kCGWindowOwnerPID,
            kCGWindowNumber,
            kCGWindowLayer,
            kCGWindowBounds,
        ]
        .map(|key| CFString::wrap_under_get_rule(key))
    };
    let own = i64::from(std::process::id());
    let Some(list) = copy_window_info(kCGWindowListOptionOnScreenOnly, kCGNullWindowID) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|window| {
            // SAFETY: the list holds dictionaries with string keys.
            let window: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(*window as CFDictionaryRef) };
            let read = |key: &CFString| window.find(key)?.downcast::<CFNumber>()?.to_i64();
            let pid = read(&owner)?;
            if pid == own {
                return None;
            }
            let place = window
                .find(&bounds)
                .and_then(|b| b.downcast::<CFDictionary>())
                .and_then(|b| CGRect::from_dict_representation(&b));
            Some(ScreenWindow {
                number: u32::try_from(read(&number)?).ok()?,
                pid: i32::try_from(pid).ok()?,
                layer: read(&layer).unwrap_or(0),
                rect: place
                    .map(|r| flash_core::controls::Rect {
                        x: r.origin.x,
                        y: r.origin.y,
                        w: r.size.width,
                        h: r.size.height,
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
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
