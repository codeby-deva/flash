//! Shortcuts made only of modifier keys, such as fn or ⌃⌥. macOS hot keys
//! always need another key, so Flash watches the modifier keys itself and
//! opens when they're tapped. See `flash_core::taps` for what counts as a tap.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use flash_core::taps::{Seen, Taps};
use tauri::{AppHandle, Manager};

/// How long nothing else may be pressed after a tap in another app.
const SETTLE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct Modifiers {
    /// The shortcut's keys, or 0 when the shortcut uses another key.
    target: AtomicU8,
    /// Settings is waiting for new keys.
    recording: AtomicBool,
    taps: Mutex<Taps>,
}

fn state(app: &AppHandle) -> &Modifiers {
    app.state::<Modifiers>().inner()
}

pub fn set_target(app: &AppHandle, mask: u8) {
    state(app).target.store(mask, Ordering::SeqCst);
}

pub fn target(app: &AppHandle) -> u8 {
    state(app).target.load(Ordering::SeqCst)
}

pub fn recording(app: &AppHandle, on: bool) {
    state(app).recording.store(on, Ordering::SeqCst);
}

/// Another key went down.
fn key(app: &AppHandle) {
    state(app).taps.lock().unwrap().key(Instant::now());
}

/// The modifiers changed. `own` is true when one of Flash's windows has the
/// keyboard; other apps' keys are only seen with Accessibility allowed.
fn flags(app: &AppHandle, held: u8, own: bool) {
    let s = state(app);
    let seen = Seen {
        presses: crate::platform::presses(),
        last_key: crate::platform::since_key(),
        own,
    };
    let Some(tapped) = s.taps.lock().unwrap().flags(held, Instant::now(), seen) else {
        return;
    };
    let app = app.clone();
    if s.recording.load(Ordering::SeqCst) {
        if own {
            tauri::async_runtime::spawn(async move { crate::tapped_while_recording(&app, tapped) });
        }
        return;
    }
    // Without Accessibility macOS hides other apps' keys, so ⌘C would look
    // like a tap of ⌘. Only Flash's own windows count then.
    if tapped == s.target.load(Ordering::SeqCst) && (own || crate::platform::trusted()) {
        tauri::async_runtime::spawn(async move {
            // Someone who goes on typing didn't mean to open Flash. Opening
            // would take the rest of their words.
            if !own {
                tokio::time::sleep(SETTLE).await;
                if crate::platform::presses() != seen.presses {
                    return;
                }
            }
            eprintln!("flash: {} tapped", flash_core::taps::name(tapped));
            crate::toggle(&app)
        });
    }
}

#[cfg(target_os = "macos")]
pub fn watch(app: &AppHandle) {
    use block2::RcBlock;
    use flash_core::taps::{COMMAND, CONTROL, FN, OPTION, SHIFT};
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};
    use std::ptr::NonNull;

    fn held(event: &NSEvent) -> u8 {
        let f = event.modifierFlags();
        [
            (NSEventModifierFlags::Shift, SHIFT),
            (NSEventModifierFlags::Control, CONTROL),
            (NSEventModifierFlags::Option, OPTION),
            (NSEventModifierFlags::Command, COMMAND),
            (NSEventModifierFlags::Function, FN),
        ]
        .iter()
        .filter(|(flag, _)| f.contains(*flag))
        .fold(0, |mask, (_, bit)| mask | bit)
    }

    /// The keys that are modifiers: ⌘, ⇧, ⌥, ⌃ on either side, and fn
    /// (the 🌐 key on newer keyboards). Caps Lock and anything else that
    /// changes the flags counts as typing.
    fn modifier_key(code: u16) -> bool {
        matches!(code, 54..=56 | 58..=63 | 179)
    }

    fn handle(app: &AppHandle, event: &NSEvent, own: bool) {
        match event.r#type() {
            NSEventType::FlagsChanged if modifier_key(event.keyCode()) => {
                flags(app, held(event), own)
            }
            NSEventType::FlagsChanged | NSEventType::KeyDown => key(app),
            _ => {}
        }
    }

    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        let mask = NSEventMask::FlagsChanged | NSEventMask::KeyDown;
        let theirs = app.clone();
        let others = RcBlock::new(move |event: NonNull<NSEvent>| {
            handle(&theirs, unsafe { event.as_ref() }, false);
        });
        let own = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            handle(&app, unsafe { event.as_ref() }, true);
            event.as_ptr()
        });
        // The monitors last as long as Flash does.
        let global = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &others);
        let local = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &own) };
        std::mem::forget(global);
        std::mem::forget(local);
    });
}

#[cfg(not(target_os = "macos"))]
pub fn watch(_app: &AppHandle) {}
