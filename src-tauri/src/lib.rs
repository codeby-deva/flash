//! Flash, the Rust build. Tauri runs the existing screens in the system's own
//! web view (WebKit on macOS) instead of a bundled Chromium. Everything that
//! touches keys, the screen or input lives here, in Rust.
//!
//! Port of the window, tray, shortcut and settings parts of `app/main.js`.

// The settings object passed to the pages is one large `json!` literal.
#![recursion_limit = "256"]

mod capture;
mod codex;
mod engine;
mod installed;
mod modifiers;
mod platform;
mod review_window;
mod store;
mod teach;
mod voice;

use engine::{engine, Engine};
use flash_core::{commands, connection, options, presets, providers};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{keychain, Store};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_opener::OpenerExt;

const BRIDGE: &str = include_str!("../bridge/sky.js");
/// A tap of fn on its own.
const DEFAULT_SHORTCUT: &str = "Fn";
const LOGIN_FLAG: &str = "--login";
const BAR: (f64, f64) = (240.0, 42.0);
const SETUP: (f64, f64) = (720.0, 596.0);
const SETUP_STEPS: [&str; 10] = [
    "welcome", "mic", "voice", "ai", "chatgpt", "any", "access", "shortcut", "practice", "ready",
];

/// What each window may send and ask for. Mirrors the allowlists in Electron's
/// `preload.js` and `setup-preload.js`; anything else is refused in Rust.
const BAR_SEND: [&str; 8] = [
    "resize", "stop", "hide", "result", "command", "next", "warm", "keyboard",
];
const BAR_INVOKE: [&str; 25] = [
    "history",
    "task",
    "again",
    "undo",
    "clearHistory",
    "seen",
    "stopWaiting",
    "apps",
    "report",
    "flows",
    "teach",
    "forgetFlow",
    "plan",
    "voice",
    "settings",
    "set",
    "connect",
    "models",
    "permissions",
    "testAccess",
    "shortcut",
    "startAtLogin",
    "checkUpdates",
    "openLink",
    "openSetup",
];
const SETUP_SEND: [&str; 9] = [
    "step", "close", "minimize", "coach", "guide", "height", "drag", "reveal", "later",
];
const SETUP_INVOKE: [&str; 11] = [
    "settings",
    "set",
    "connect",
    "account",
    "connector",
    "onDevice",
    "permissions",
    "inspectServer",
    "getKey",
    "startAtLogin",
    "setup",
];

struct Marks {
    generation: AtomicU64,
    /// The last mark was Flash's own pointer.
    pointer: AtomicBool,
}

struct Escape {
    last: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct SetupState {
    start: Mutex<Option<String>>,
}

/// No page records the microphone or camera: voice records in Rust.
pub(crate) fn no_media<R: tauri::Runtime>(
    _: tauri::Webview<R>,
    _: tauri::webview::PermissionKind,
) -> tauri::webview::PermissionResponse {
    tauri::webview::PermissionResponse::Deny
}

fn bridge(role: &str) -> String {
    BRIDGE.replace("__ROLE__", role)
}

/// A message from Flash itself in the language the person chose.
pub(crate) fn words(app: &AppHandle, text: &str) -> String {
    flash_core::words::say(with_store(app, ui_language), text)
}

/// The words of a message to a page: its title, text and button labels. An
/// answer from the AI is only changed when it is a word of Flash's own.
fn worded(language: &str, mut data: Value) -> Value {
    if language == "en" {
        return data;
    }
    let reply = data["kind"] == "reply";
    let say = |text: &str| {
        if reply {
            flash_core::words::exact(language, text)
        } else {
            flash_core::words::say(language, text)
        }
    };
    match &mut data {
        Value::String(text) => *text = say(text),
        Value::Object(fields) => {
            for (name, value) in fields.iter_mut() {
                match name.as_str() {
                    "title" | "text" | "label" | "problem" | "reason" => {
                        if let Value::String(text) = value {
                            *text = say(text);
                        }
                    }
                    "notice" | "left" | "right" => *value = worded(language, value.take()),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    data
}

pub(crate) fn ui(app: &AppHandle, name: &str, data: Value) {
    let data = if ["status", "end"].contains(&name) {
        worded(with_store(app, ui_language), data)
    } else {
        data
    };
    let _ = app.emit_to("bar", "ui", json!([name, data]));
}

pub(crate) fn setup_send(app: &AppHandle, name: &str, data: Value) {
    let data = if name == "heard" && data["failed"] == true {
        worded(with_store(app, ui_language), data)
    } else {
        data
    };
    let _ = app.emit_to("setup", "setup", json!([name, data]));
}

pub(crate) fn with_store<T>(app: &AppHandle, f: impl FnOnce(&Store) -> T) -> T {
    let state = app.state::<Mutex<Store>>();
    let store = state.lock().unwrap();
    f(&store)
}

fn write_store(app: &AppHandle, next: Map<String, Value>) -> Result<(), String> {
    app.state::<Mutex<Store>>().lock().unwrap().write(next)
}

fn config(app: &AppHandle) -> Map<String, Value> {
    with_store(app, |s| s.config.clone())
}

/// A key from the environment. A custom key only applies to its own address.
fn env_key_for(
    config: &Map<String, Value>,
    env: &std::collections::HashMap<String, String>,
    id: &str,
) -> Option<String> {
    let variable = providers::env_var(id)?;
    let value = env.get(variable)?.clone();
    if id == "custom" {
        let root = env
            .get("OPENSKY_CUSTOM_BASE_URL")
            .and_then(|u| providers::normalize_base_url(u).ok());
        if root.is_none() || root.as_deref() != config.get("customBaseUrl").and_then(Value::as_str)
        {
            return None;
        }
    }
    Some(value)
}

fn env_key(store: &Store, id: &str) -> Option<String> {
    env_key_for(&store.config, &store.env, id)
}

fn has_key(store: &Store, id: &str) -> bool {
    env_key(store, id).is_some()
        || providers::slot(id).is_some_and(|slot| store.config.contains_key(slot))
}

pub(crate) fn provider_id(store: &Store) -> String {
    store
        .str("provider")
        .map(str::to_string)
        .or_else(|| providers::available_key(|id| has_key(store, id)).map(str::to_string))
        .unwrap_or_else(|| "chatgpt".into())
}

pub(crate) fn configured(app: &AppHandle) -> bool {
    with_store(app, |s| {
        s.str("provider").is_some() || providers::available_key(|id| has_key(s, id)).is_some()
    })
}

/// The key for a service, from the environment or the Keychain. Never logged.
pub(crate) fn api_key(app: &AppHandle, id: &str) -> Option<String> {
    let (env, slot, root) = with_store(app, |s| {
        (
            env_key(s, id),
            providers::slot(id).filter(|slot| s.config.contains_key(*slot)),
            s.str("customBaseUrl").unwrap_or("").to_string(),
        )
    });
    if env.is_some() {
        return env;
    }
    let secret = keychain::get(slot?)?;
    if id != "custom" {
        return Some(secret);
    }
    // Checked again at use, in case the settings file was edited by hand.
    secret
        .strip_prefix(&format!("{root}\n"))
        .map(str::to_string)
}

pub(crate) fn endpoint(app: &AppHandle, id: &str) -> Option<String> {
    if id == "custom" {
        return with_store(app, |s| {
            s.str("customBaseUrl").map(providers::custom_endpoint)
        });
    }
    providers::find(id).map(|p| p.endpoint.to_string())
}

/// The name the person gave Flash, if they changed it.
pub(crate) fn call_name(store: &Store) -> Option<String> {
    store
        .str("callName")
        .filter(|n| commands::valid_name(n))
        .map(str::to_string)
}

/// The person's own instructions for the AI, with the name it answers to.
pub(crate) fn ai_preferences(store: &Store) -> String {
    let own = store.str("preferences").unwrap_or("").trim().to_string();
    match call_name(store) {
        Some(name) => format!("The user calls you {name}.\n{own}")
            .trim()
            .to_string(),
        None => own,
    }
}

/// The language of Flash's own words: English or Spanish.
pub(crate) fn ui_language(store: &Store) -> &'static str {
    match store.str("uiLanguage") {
        Some("en") => "en",
        Some("es") => "es",
        _ if platform::locale().to_lowercase().starts_with("es") => "es",
        _ => "en",
    }
}

/// The language people speak and type to Flash.
pub(crate) fn language(store: &Store) -> String {
    store
        .str("language")
        .unwrap_or(options::DEFAULT_LANGUAGE)
        .to_string()
}

/// Apps whose windows are always covered: their bundle id and name.
pub(crate) fn private_apps(store: &Store) -> Vec<(String, String)> {
    options::apps(store.config.get("privateApps"))
}

/// The person's own note for the AI about one app.
pub(crate) fn app_note(store: &Store, id: &str) -> Option<String> {
    store
        .config
        .get("appNotes")
        .and_then(|notes| notes.get(id))
        .and_then(|note| note["text"].as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Who gets the pictures, by the name people know.
pub(crate) fn service_name(app: &AppHandle, id: &str, label: &str) -> String {
    if id != "custom" {
        return label.to_string();
    }
    let root = with_store(app, |s| s.str("customBaseUrl").unwrap_or("").to_string());
    presets::for_root(&root).map_or_else(
        || {
            root.trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or(label)
                .to_string()
        },
        |p| p.name.to_string(),
    )
}

/// Tasks already done, the newest last.
#[derive(Default)]
pub(crate) struct Tasks(Mutex<Vec<flash_core::history::Task>>);

fn tasks_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    Some(app.path().app_config_dir().ok()?.join("history.json"))
}

fn load_tasks(app: &AppHandle) {
    if let Some(text) = tasks_file(app).and_then(|path| std::fs::read_to_string(path).ok()) {
        *app.state::<Tasks>().0.lock().unwrap() = flash_core::history::read(&text);
    }
}

fn save_tasks(app: &AppHandle) {
    let Some(path) = tasks_file(app) else { return };
    let text = {
        let state = app.state::<Tasks>();
        let list = state.0.lock().unwrap();
        serde_json::to_string(&*list).unwrap_or_default()
    };
    if store::write_file(&path, text.as_bytes()).is_err() {
        eprintln!("flash: the history couldn’t be saved");
    }
}

/// Add a finished request to the history, if the person keeps one.
pub(crate) fn keep_task(app: &AppHandle, task: flash_core::history::Task) {
    let keeps = with_store(app, |s| s.flag("history") != Some(false));
    if !keeps || !flash_core::history::worth_keeping(&task) {
        return;
    }
    flash_core::history::add(&mut app.state::<Tasks>().0.lock().unwrap(), task);
    save_tasks(app);
}

pub(crate) fn slow(app: &AppHandle) -> bool {
    with_store(app, |s| s.flag("slow").unwrap_or(false))
}

pub(crate) fn bar_focused(app: &AppHandle) -> bool {
    app.get_webview_window("bar")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false)
}

/// A display's work area in logical points: (x, y, width, height).
fn area_of(m: &tauri::Monitor) -> (f64, f64, f64, f64) {
    let scale = m.scale_factor();
    let area = m.work_area();
    (
        area.position.x as f64 / scale,
        area.position.y as f64 / scale,
        area.size.width as f64 / scale,
        area.size.height as f64 / scale,
    )
}

/// The work area of the display the bar is on, or else the main display.
fn work_area(app: &AppHandle) -> (f64, f64, f64, f64) {
    app.get_webview_window("bar")
        .and_then(|bar| bar.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())
        .map(|m| area_of(&m))
        .unwrap_or((0.0, 25.0, 1440.0, 875.0))
}

pub(crate) fn work_area_height(app: &AppHandle) -> (f64, f64) {
    let (_, y, _, h) = work_area(app);
    (y, h)
}

/// The top center the bar hangs from, and when Flash last moved it.
#[derive(Default)]
struct BarPlace {
    anchor: Mutex<Option<(f64, f64)>>,
    placed: Mutex<Option<Instant>>,
}

/// The bar's top center. It starts at the top of the screen; once the bar
/// has been dragged, it stays where it was put.
fn bar_anchor(app: &AppHandle) -> (f64, f64) {
    let anchor = *app.state::<BarPlace>().anchor.lock().unwrap();
    anchor.unwrap_or_else(|| {
        let (x, y, w, _) = work_area(app);
        (x + w / 2.0, y + 7.0)
    })
}

/// The bar moved. When Flash didn't just move it, the person dragged it.
/// macOS resizes and moves a window in two steps, and reports both, so
/// anything soon after Flash placed the bar is Flash's own doing.
fn bar_moved(app: &AppHandle) {
    let place = app.state::<BarPlace>();
    if place
        .placed
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < Duration::from_millis(400))
    {
        return;
    }
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    if !bar.is_visible().unwrap_or(false) {
        return;
    }
    if let (Ok(at), Ok(size), Ok(scale)) =
        (bar.outer_position(), bar.outer_size(), bar.scale_factor())
    {
        let (x, y, width) = (
            at.x as f64 / scale,
            at.y as f64 / scale,
            size.width as f64 / scale,
        );
        *place.anchor.lock().unwrap() = Some((x + width / 2.0, y));
    }
}

/// Where a question drops down from the bar, so it looks like part of it.
pub(crate) fn below_bar(app: &AppHandle, width: f64) -> (f64, f64) {
    let (x, y, w, h) = work_area(app);
    let (center, top) = bar_anchor(app);
    (
        (center - width / 2.0).clamp(x, x + w - width).round(),
        top.clamp(y, y + h).round(),
    )
}

fn place_bar(app: &AppHandle, width: f64, height: f64) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let (center, top) = bar_anchor(app);
    let (x, y, w, h) = work_area(app);
    let width = width.clamp(120.0, w);
    let height = height.clamp(30.0, h - 14.0);
    // Grow from the top center, but stay on the screen.
    let left = (center - width / 2.0).clamp(x, x + w - width).round();
    let top = top.clamp(y, y + h - height).round();
    *app.state::<BarPlace>().placed.lock().unwrap() = Some(Instant::now());
    let _ = bar.set_size(tauri::LogicalSize::new(width, height));
    let _ = bar.set_position(tauri::LogicalPosition::new(left, top));
}

fn build_windows(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "bar", WebviewUrl::App("bar.html".into()))
        .title("Flash")
        .inner_size(BAR.0, BAR.1)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .maximizable(false)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        // The keyboard stays with the app people are using. See `take_keyboard`.
        .focusable(false)
        .focused(false)
        .visible(false)
        .initialization_script(bridge("bar"))
        .on_permission_request(no_media)
        .build()?;
    place_bar(app, BAR.0, BAR.1);
    let (x, y, w, h) = app
        .primary_monitor()?
        .map(|m| {
            let s = m.scale_factor();
            (
                m.position().x as f64 / s,
                m.position().y as f64 / s,
                m.size().width as f64 / s,
                m.size().height as f64 / s,
            )
        })
        .unwrap_or((0.0, 0.0, 1440.0, 900.0));
    let overlay = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay.html".into()))
        .title("Flash")
        .position(x, y)
        .inner_size(w, h)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        // Labels and Flash's own pointer stay out of every screenshot.
        .content_protected(true)
        .visible(false)
        .initialization_script(bridge("overlay"))
        .on_permission_request(no_media)
        .build()?;
    // Linux can't do this before the window is first shown.
    #[cfg(target_os = "macos")]
    overlay.set_ignore_cursor_events(true)?;
    #[cfg(not(target_os = "macos"))]
    let _ = overlay;
    Ok(())
}

/// Marks are placed on the overlay window. macOS doesn't always put that window
/// exactly over the screen, and then every mark would be off by as much.
fn on_overlay(overlay: &tauri::WebviewWindow, data: &mut Value) {
    use flash_core::picture::onto;
    let (Ok(screen), Ok(place), Ok(size), Ok(factor)) = (
        capture::bounds(),
        overlay.inner_position(),
        overlay.inner_size(),
        overlay.scale_factor(),
    ) else {
        return;
    };
    let (place, size) = (
        place.to_logical::<f64>(factor),
        size.to_logical::<f64>(factor),
    );
    if size.width < 1.0 || size.height < 1.0 {
        return;
    }
    let across = ((screen.x, screen.width), (place.x, size.width));
    let down = ((screen.y, screen.height), (place.y, size.height));
    for (at, long, (from, to)) in [("x", "w", across), ("y", "h", down)] {
        if let Some(v) = data[at].as_f64() {
            data[at] = json!(onto(v, from, to));
        }
        if let Some(v) = data[long].as_f64() {
            data[long] = json!(v * from.1 / to.1);
        }
    }
}

/// The request is over. Flash's own pointer leaves a moment later.
pub(crate) fn pointer_leaves(app: &AppHandle) {
    let marks = app.state::<Marks>();
    if !marks.pointer.load(Ordering::SeqCst) {
        return;
    }
    let generation = marks.generation.load(Ordering::SeqCst);
    clear_after(app, generation, 900);
}

fn clear_after(app: &AppHandle, generation: u64, wait: u64) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        if app.state::<Marks>().generation.load(Ordering::SeqCst) == generation {
            clear_overlay(&app);
        }
    });
}

pub(crate) fn mark(app: &AppHandle, mut data: Value) {
    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    let _ = overlay.show();
    on_overlay(&overlay, &mut data);
    if data["around"].is_object() {
        on_overlay(&overlay, &mut data["around"]);
    }
    let _ = app.emit_to("overlay", "mark", json!([data]));
    let marks = app.state::<Marks>();
    let generation = marks.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let action = data["action"].as_str().unwrap_or("");
    // The pointer stays between steps, until the request is over.
    let pointer = matches!(action, "pointer" | "tap");
    marks.pointer.store(pointer, Ordering::SeqCst);
    clear_after(app, generation, if pointer { 60_000 } else { 7000 });
}

pub(crate) fn clear_overlay(app: &AppHandle) {
    app.state::<Marks>()
        .generation
        .fetch_add(1, Ordering::SeqCst);
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
        let _ = app.emit_to("overlay", "clear", json!([]));
    }
}

/// While Flash clicks, the click goes through the bar to what's under it.
pub(crate) fn click_through(app: &AppHandle, on: bool) {
    if let Some(bar) = app.get_webview_window("bar") {
        let _ = bar.set_ignore_cursor_events(on);
        // Waits for the answer, so the change above has been made too.
        let _ = bar.is_visible();
    }
}

/// Esc stops while Flash works; a second Esc within a second hides the bar.
pub(crate) fn watch_escape(app: &AppHandle, on: bool) {
    let shortcuts = app.global_shortcut();
    let registered = shortcuts.is_registered("Escape");
    if !on {
        if registered {
            let _ = shortcuts.unregister("Escape");
        }
        return;
    }
    if registered {
        return;
    }
    let _ = shortcuts.on_shortcut("Escape", |app, _, event| {
        if event.state != ShortcutState::Pressed {
            return;
        }
        let twice = {
            let escape = app.state::<Escape>();
            let mut last = escape.last.lock().unwrap();
            let twice = last.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
            *last = Some(Instant::now());
            twice
        };
        engine(app).stop("");
        if twice {
            hide_bar(app);
        } else {
            engine(app).end("note", json!("Stopped. Press Esc again to hide."));
        }
    });
}

fn hide_bar(app: &AppHandle) {
    if holds_keyboard(app) {
        give_back(app);
    }
    if let Some(bar) = app.get_webview_window("bar") {
        let _ = bar.hide();
        // Next time it opens fresh, without an old message in the way.
        ui(app, "hidden", Value::Null);
    }
}

/// The icon, the shortcut and a second launch all lead here.
fn open(app: &AppHandle) {
    if with_store(app, |s| s.flag("onboarded").unwrap_or(false)) {
        show(app);
    } else {
        let step = with_store(app, |s| s.str("setupStep").map(str::to_string));
        open_setup(app, step.as_deref());
    }
}

fn show(app: &AppHandle) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let opened = !bar.is_visible().unwrap_or(false);
    if !bar.is_focused().unwrap_or(false) {
        remember_front(app);
    }
    let _ = bar.show();
    // Back where the person left it, whatever the window manager thinks.
    if let (Ok(size), Ok(scale)) = (bar.outer_size(), bar.scale_factor()) {
        place_bar(app, size.width as f64 / scale, size.height as f64 / scale);
    }
    // It never takes the keyboard: people may be typing somewhere else.
    if opened && !engine(app).busy.load(Ordering::SeqCst) {
        ui(app, "opened", Value::Null);
    }
}

/// Someone clicked the text field, or opened Settings.
fn take_keyboard(app: &AppHandle) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let _ = bar.set_focusable(true);
    let _ = bar.set_focus();
    let _ = AsRef::<tauri::Webview>::as_ref(&bar).set_focus();
    ui(app, "focus", Value::Null);
}

/// The bar can't get the keyboard again until someone clicks its text field.
fn refuse_keyboard(app: &AppHandle) {
    if let Some(bar) = app.get_webview_window("bar") {
        let _ = bar.set_focusable(false);
    }
}

/// Another app came to the front, or Flash itself did. macOS also does that
/// at launch, and for a click on one of the bar's buttons or a drag. Unless
/// someone is typing in Flash, the app they were using gets the keyboard back.
fn front_changed(app: &AppHandle) {
    remember_front(app);
    engine(app).front_changed();
    if !in_front() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Wait for the end of the click, and for the page to say what it was.
        while platform::pressing() {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        if !bar_focused(&app) {
            release(&app).await;
        }
    });
}

/// Always running on a Mac, and nothing happens there by itself.
const NEUTRAL: &str = "com.apple.finder";

/// Remember which app gets the keyboard back.
fn remember_front(app: &AppHandle) {
    use flash_core::focus::{came_from, CameFrom};
    // `cargo tauri dev` inherits this from the terminal it runs in.
    let launcher = tauri::is_dev()
        .then(|| std::env::var("__CFBundleIdentifier").ok())
        .flatten();
    let front = platform::front_app();
    let seen = front.as_ref().map(|f| (f.pid, f.id.as_str()));
    let engine = engine(app);
    let mut previous = engine.previous.lock().unwrap();
    match came_from(seen, own_pid(), launcher.as_deref()) {
        CameFrom::Remember => *previous = front,
        CameFrom::Launcher if previous.is_none() => *previous = platform::running(NEUTRAL),
        CameFrom::Launcher | CameFrom::Keep => {}
    }
}

fn own_pid() -> i32 {
    std::process::id() as i32
}

/// Flash itself is the app in front.
pub(crate) fn in_front() -> bool {
    platform::front_app().is_some_and(|f| f.pid == own_pid())
}

/// The bar has the keyboard, or Flash is in front with nothing to type into.
/// Setup is a window people use, so it keeps the keyboard.
fn holds_keyboard(app: &AppHandle) -> bool {
    bar_focused(app) || (in_front() && app.get_webview_window("setup").is_none())
}

fn give_back(app: &AppHandle) {
    let previous = engine(app).previous.lock().unwrap().clone();
    if !previous.is_some_and(|p| platform::activate(p.pid)) {
        if let Some(finder) = platform::running(NEUTRAL) {
            platform::activate(finder.pid);
        }
    }
}

/// Hand the keyboard back to the app the person came from, and wait until it
/// has it. Until then the bar would look as if the person had taken over.
pub(crate) async fn release(app: &AppHandle) {
    if !holds_keyboard(app) {
        return;
    }
    refuse_keyboard(app);
    give_back(app);
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if !holds_keyboard(app) {
            return;
        }
    }
}

pub(crate) fn open_setup(app: &AppHandle, step: Option<&str>) {
    let wanted = step.filter(|s| SETUP_STEPS.contains(s)).map(str::to_string);
    if let Some(win) = app.get_webview_window("setup") {
        if let Some(step) = &wanted {
            setup_send(app, "go", json!(step));
        }
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }
    app.state::<SetupState>()
        .start
        .lock()
        .unwrap()
        .clone_from(&wanted);
    let (x, y, w, h) = work_area(app);
    let scale = (w / (SETUP.0 + 32.0))
        .min(h / (SETUP.1 + 32.0))
        .clamp(0.8, 1.0);
    let (width, height) = ((SETUP.0 * scale).round(), (SETUP.1 * scale).round());
    let built = WebviewWindowBuilder::new(app, "setup", WebviewUrl::App("setup.html".into()))
        .title("Flash")
        .inner_size(width, height)
        .position(
            (x + (w - width) / 2.0).round(),
            (y + ((h - height) * 0.55).max(0.0)).round(),
        )
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .maximizable(false)
        .shadow(true)
        .initialization_script(bridge("setup"))
        .on_permission_request(no_media)
        .build();
    if let Ok(win) = built {
        let _ = win.set_zoom(scale);
        let _ = win.set_focus();
    }
}

/// Where Flash keeps its copy of OpenAI's Codex program.
pub(crate) fn connector_folder(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("connector"))
        .map_err(|_| "Flash couldn’t find its data folder.".to_string())
}

/// The models on the person's ChatGPT plan, after signing in if asked.
async fn chatgpt_models(app: &AppHandle, login: bool) -> Result<Value, String> {
    let folder = connector_folder(app)?;
    let version = app.package_info().version.to_string();
    let opener = app.clone();
    let models = codex::account(&folder, &version, login, move |url| {
        opener
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| "Couldn’t open the sign-in page.".to_string())
    })
    .await?;
    Ok(json!(models))
}

pub(crate) fn copy_image(app: &AppHandle, image: image::RgbaImage) -> Result<(), String> {
    let (w, h) = image.dimensions();
    let picture = tauri::image::Image::new_owned(image.into_raw(), w, h);
    app.clipboard()
        .write_image(&picture)
        .map_err(|_| "Couldn’t copy the screenshot.".to_string())
}

/// Open a listed folder or app, an installed app the request named, or a
/// website in a new tab of the browser the person uses. Names were validated
/// against those lists, an address is only a site's name, and no shell is involved. `behind` keeps the person's app in
/// front. Says which app it opened, or nothing for a website.
pub(crate) fn open_program(name: &str, behind: bool) -> Result<Option<String>, String> {
    let folder = match name {
        "desktop" => dirs::desktop_dir(),
        "downloads" => dirs::download_dir(),
        "documents" => dirs::document_dir(),
        "pictures" => dirs::picture_dir(),
        "videos" => dirs::video_dir(),
        _ => None,
    };
    let mut command = std::process::Command::new("/usr/bin/open");
    if behind {
        command.arg("-g");
    }
    let mut opened = None;
    if name.starts_with("https://") {
        // Checked again here, right before it leaves Flash.
        command.arg(commands::site(name).ok_or("Unsupported app")?);
    } else if let Some(dir) = folder {
        command.arg(dir);
        opened = Some("Finder".to_string());
    } else {
        if let Some((mac, _)) = commands::program(name) {
            command.args(["-a", mac]);
            opened = Some(mac.to_string());
        } else {
            // An app the request named. Only one that is really there opens.
            let path = installed::path(name).ok_or("Unsupported app")?;
            command.arg("-a").arg(path);
            opened = Some(name.to_string());
        }
    }
    let status = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| format!("Could not open {name}."))?;
    if status.success() {
        Ok(opened)
    } else if let Some(url) = commands::named_site(name) {
        // The app isn't installed, but it has a website.
        open_program(&url, behind)
    } else {
        Err(format!("Could not open {name}."))
    }
}

/// Open an app by its bundle id, which came from the person's own recording.
pub(crate) fn open_bundle(id: &str) -> Result<(), String> {
    let known = options::apps(Some(&json!([{ "id": id, "name": "app" }])));
    if known.is_empty() {
        return Err("Unsupported app".into());
    }
    let status = std::process::Command::new("/usr/bin/open")
        .args(["-b", id])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status {
        Ok(status) if status.success() => Ok(()),
        _ => Err("Unsupported app".into()),
    }
}

/// Requests done before, the newest first. The steps come with `task`.
fn history(app: &AppHandle) -> Value {
    let engine = engine(app);
    let state = app.state::<Tasks>();
    let list = state.0.lock().unwrap();
    let rows: Vec<Value> = list
        .iter()
        .rev()
        .map(|t| json!({ "at": t.at, "request": t.request, "end": t.end, "steps": t.steps.len() }))
        .collect();
    let seen = engine
        .seen
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| json!({ "to": s.to, "at": s.at }));
    let waiting = engine
        .waiting
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| json!({ "app": w.app, "request": w.request }));
    json!({ "tasks": rows, "seen": seen, "waiting": waiting })
}

fn find_task(app: &AppHandle, at: &Value) -> Result<flash_core::history::Task, String> {
    let state = app.state::<Tasks>();
    let list = state.0.lock().unwrap();
    list.iter()
        .rev()
        .find(|t| Some(t.at) == at.as_u64())
        .cloned()
        .ok_or_else(|| "That task isn’t there any more.".to_string())
}

/// What helps to find a problem, copied for the person to paste where they like.
fn copy_report(app: &AppHandle) -> Result<(), String> {
    let (id, review, flags) = with_store(app, |s| {
        let id = provider_id(s);
        let on = |name: &str, usual: bool| s.flag(name).unwrap_or(usual);
        (
            id,
            flash_core::review::review_level(s.str("reviewMode")).to_string(),
            format!(
                "background {}, one app {}, practice {}, button names {}",
                on("background", true),
                on("onlyApp", false),
                on("practice", false),
                options::shares(&s.config)
            ),
        )
    });
    // The name of someone's own server or model can be private.
    let model = if id == "custom" {
        "their own server".to_string()
    } else {
        format!(
            "{id} {}",
            with_store(app, |s| providers::model(&s.config, &id))
        )
    };
    let permissions = permission_state();
    let allowed = |name: &str| permissions[name].as_str().unwrap_or("").to_string();
    let facts = [
        ("Version", app.package_info().version.to_string()),
        (
            "System",
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        ),
        ("AI", model),
        ("Asks before", review),
        ("Settings", flags),
        ("Click and type", allowed("input")),
        ("See the screen", allowed("screen")),
        ("Microphone", allowed("mic")),
    ];
    let state = app.state::<Tasks>();
    let last = state.0.lock().unwrap().last().cloned();
    let text = flash_core::history::report(&facts, last.as_ref());
    app.clipboard()
        .write_text(text)
        .map_err(|_| "Couldn’t copy the report.".to_string())
}

fn permission_state() -> Value {
    json!({
        "input": if platform::trusted() { "ready" } else { "allow" },
        "screen": if platform::screen_allowed() { "ready" } else { "allow" },
        "mic": voice::mic_state(),
        "detail": "Allow Accessibility to click and type.",
    })
}

fn credentials(store: &Store) -> Value {
    let mut result = Map::new();
    for id in [
        "openai",
        "google",
        "api",
        "vercel",
        "deepseek",
        "custom",
        "openrouter",
        "trustedrouter",
        "routerlive",
        "gemini",
    ] {
        let saved = providers::slot(id).is_some_and(|slot| store.config.contains_key(slot));
        let env = env_key(store, id).and(providers::env_var(id));
        result.insert(id.into(), json!({ "saved": saved, "env": env }));
    }
    let root = store
        .env
        .get("OPENSKY_CUSTOM_BASE_URL")
        .filter(|_| store.env.contains_key("OPENSKY_CUSTOM_API_KEY"))
        .and_then(|u| providers::normalize_base_url(u).ok())
        .unwrap_or_default();
    result["custom"]["envBaseUrl"] = json!(root);
    Value::Object(result)
}

fn shortcut_keys(shortcut: &str) -> Vec<String> {
    shortcut
        .split('+')
        .map(|k| match k {
            "Control" => "⌃".to_string(),
            "Alt" | "Option" => "⌥".to_string(),
            "Shift" => "⇧".to_string(),
            "Command" | "CommandOrControl" | "Super" => "⌘".to_string(),
            "Fn" => "fn".to_string(),
            other => other.to_string(),
        })
        .collect()
}

fn settings(app: &AppHandle) -> Value {
    let login = app.autolaunch().is_enabled().unwrap_or(false);
    let shortcut = with_store(app, |s| {
        s.str("shortcut").unwrap_or(DEFAULT_SHORTCUT).to_string()
    });
    with_store(app, |s| {
        let id = provider_id(s);
        let mut models = Map::new();
        for p in providers::PROVIDERS {
            models.insert(p.id.into(), json!(providers::model(&s.config, p.id)));
        }
        json!({
            "version": app.package_info().version.to_string(),
            "packaged": !cfg!(debug_assertions),
            "automaticUpdates": s.flag("automaticUpdates") != Some(false),
            "updatesItself": false,
            "updateProgress": "",
            "provider": id,
            "configured": s.str("provider").is_some() || providers::available_key(|p| has_key(s, p)).is_some(),
            "model": providers::model(&s.config, &id),
            "models": models,
            "locale": ui_language(s),
            "credentials": credentials(s),
            "customBaseUrl": s.str("customBaseUrl").unwrap_or(""),
            "presets": presets::PRESETS,
            "customService": s
                .str("customBaseUrl")
                .and_then(presets::for_root)
                .map(|p| p.name),
            "hears": "here",
            "language": language(s),
            "languages": [
                { "id": "en", "label": "English", "native": "English", "whisper": true, "examples": null, "status": null },
                { "id": "es", "label": "Spanish", "native": "Español", "whisper": true, "examples": ["Desplázate hacia abajo"], "status": null },
            ],
            "preferences": s.str("preferences").unwrap_or(""),
            "callName": s.str("callName").unwrap_or(""),
            "slow": s.flag("slow").unwrap_or(false),
            "reviewMode": flash_core::review::review_level(s.str("reviewMode")),
            "shareControls": options::shares(&s.config),
            "controlNames": true,
            // Pages that only this build has.
            "own": true,
            "background": s.flag("background") != Some(false),
            "onlyApp": s.flag("onlyApp").unwrap_or(false),
            "practice": s.flag("practice").unwrap_or(false),
            "speak": s.flag("speak").unwrap_or(false),
            "history": s.flag("history") != Some(false),
            "uiLanguage": s.str("uiLanguage").unwrap_or("auto"),
            "privateApps": s.config.get("privateApps").cloned().unwrap_or(json!([])),
            "appNotes": s.config.get("appNotes").cloned().unwrap_or(json!({})),
            "pointerMode": s.str("pointerMode").unwrap_or("sensitive"),
            "speed": s.str("speed").unwrap_or(""),
            "shortcut": shortcut,
            "shortcutKeys": shortcut_keys(&shortcut),
            "shortcutFixed": false,
            "show": s.str("show").unwrap_or("both"),
            "startAtLogin": login,
            "startAtLoginAvailable": true,
            "startAtLoginError": null,
            "startedAtLogin": std::env::args().any(|a| a == LOGIN_FLAG),
            "voice": s.flag("voice") != Some(false),
            "autoListen": s.flag("autoListen").unwrap_or(true),
            "voiceOnline": s.flag("voiceOnline").unwrap_or(false),
            // The Mac turns speech into text itself; nothing to install.
            "packagedVoice": cfg!(target_os = "macos"),
            "onboarded": s.flag("onboarded").unwrap_or(false),
            "setupStep": s.str("setupStep").unwrap_or(""),
            "platform": std::env::consts::OS.replace("macos", "darwin"),
            "hypr": false,
            "gnome": false,
            "permissions": permission_state(),
        })
    })
}

fn register_shortcut(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    if let Some(mask) = flash_core::taps::parse(shortcut) {
        modifiers::set_target(app, mask);
        return Ok(());
    }
    modifiers::set_target(app, 0);
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                eprintln!("flash: shortcut pressed");
                toggle(app);
            }
        })
        .map_err(|_| "taken".to_string())
}

fn unregister_shortcut(app: &AppHandle, shortcut: &str) {
    if flash_core::taps::parse(shortcut).is_some() {
        modifiers::set_target(app, 0);
    } else {
        let _ = app.global_shortcut().unregister(shortcut);
    }
}

fn shortcut_registered(app: &AppHandle, shortcut: &str) -> bool {
    match flash_core::taps::parse(shortcut) {
        Some(mask) => modifiers::target(app) == mask,
        None => app.global_shortcut().is_registered(shortcut),
    }
}

/// Modifier keys were tapped while Settings waits for a new shortcut.
pub(crate) fn tapped_while_recording(app: &AppHandle, keys: u8) {
    shortcut_action(app, "change", Some(&flash_core::taps::name(keys)));
    ui(app, "open", json!("shortcut"));
}

/// The shortcut opens Flash, and closes it again whatever it's doing. It never
/// moves the keyboard.
pub(crate) fn toggle(app: &AppHandle) {
    // A key that bounces, or two ways of noticing one press, is one press.
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(350)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let shown = app
        .get_webview_window("bar")
        .is_some_and(|bar| bar.is_visible().unwrap_or(false));
    if !shown {
        return open(app);
    }
    // Nothing goes on behind a hidden bar: no microphone and no clicks.
    let engine = engine(app);
    if voice::active(app) || engine.busy.load(Ordering::SeqCst) {
        engine.stop("");
    }
    hide_bar(app);
}

fn current_shortcut(app: &AppHandle) -> String {
    with_store(app, |s| {
        s.str("shortcut").unwrap_or(DEFAULT_SHORTCUT).to_string()
    })
}

/// A shortcut needs Control, Option or Command, plus one other key, or only
/// modifier keys tapped on their own (fn counts). Shift alone would steal
/// ordinary typing.
fn suitable(value: &str) -> bool {
    if flash_core::taps::parse(value).is_some() {
        return true;
    }
    let parts: Vec<&str> = value.split('+').collect();
    let Some((key, held)) = parts.split_last() else {
        return false;
    };
    !key.is_empty()
        && !["Command", "Super", "Control", "Alt", "Shift"].contains(key)
        && held
            .iter()
            .any(|m| ["Command", "Super", "Control", "Alt"].contains(m))
        && held
            .iter()
            .all(|m| ["Command", "Super", "Control", "Alt", "Shift"].contains(m))
}

/// Port of `hotkey.js`: pause while new keys are pressed, so the old ones
/// don't hide the window, and keep the old keys if the new ones fail.
fn shortcut_action(app: &AppHandle, action: &str, value: Option<&str>) -> Value {
    let current = current_shortcut(app);
    let resume = || {
        if !shortcut_registered(app, &current) {
            let _ = register_shortcut(app, &current);
        }
    };
    modifiers::recording(app, action == "record");
    match action {
        "record" => {
            unregister_shortcut(app, &current);
            Value::Null
        }
        "cancel" => {
            resume();
            Value::Null
        }
        "change" => {
            let Some(value) = value.filter(|v| suitable(v)) else {
                resume();
                return json!({ "error": "unsuitable", "keys": shortcut_keys(value.unwrap_or("")) });
            };
            unregister_shortcut(app, &current);
            if register_shortcut(app, value).is_err() {
                resume();
                return json!({ "error": "taken", "keys": shortcut_keys(value) });
            }
            let mut next = config(app);
            next.insert("shortcut".into(), json!(value));
            if write_store(app, next).is_err() {
                unregister_shortcut(app, value);
                resume();
                return json!({ "error": "taken", "keys": shortcut_keys(value) });
            }
            refresh(app);
            json!({ "value": value })
        }
        _ => Value::Null,
    }
}

fn refresh(app: &AppHandle) {
    let data = settings(app);
    ui(app, "prefs", data.clone());
    setup_send(app, "prefs", data);
}

/// The text of a setting's window never decides more than that setting.
fn change(app: &AppHandle, name: &str, value: Value) -> Result<Value, String> {
    let next = options::set_option(&config(app), name, value)?;
    write_store(app, next)?;
    if ["language", "preferences", "speed", "localVoice", "voice"].contains(&name) {
        engine(app).stop("");
        engine(app).forget();
    }
    if name == "uiLanguage" {
        if let (Some(icon), Ok(menu)) = (app.tray_by_id("flash"), tray_menu(app)) {
            let _ = icon.set_menu(Some(menu));
        }
    }
    refresh(app);
    Ok(settings(app))
}

/// Connect only after the form checks pass. Until then, the AI that worked
/// before stays in place.
fn connect(app: &AppHandle, choice: &Value) -> Result<Value, String> {
    let id = choice["connection"].as_str().unwrap_or("");
    let model = choice["model"].as_str().ok_or("Choose a model first.")?;
    let key = choice["key"].as_str().unwrap_or("");
    if providers::find(id).is_none() && id != connection::CHATGPT {
        let name = providers::NOT_YET
            .iter()
            .find(|(p, _)| *p == id)
            .map(|(_, n)| *n)
            .unwrap_or("That connection");
        return Err(format!(
            "{name} isn’t in the Rust build of Flash yet. Use an API key or your own server."
        ));
    }
    let current = config(app);
    let base_url = choice["address"].as_str().map(str::to_string).or_else(|| {
        current
            .get("customBaseUrl")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let env_active = with_store(app, |s| {
        let mut probe = s.config.clone();
        if let Some(url) = base_url
            .as_deref()
            .and_then(|u| providers::normalize_base_url(u).ok())
        {
            probe.insert("customBaseUrl".into(), json!(url));
        }
        env_key_for(&probe, &s.env, id).is_some()
    });
    let before =
        flash_core::review::review_level(current.get("reviewMode").and_then(Value::as_str));
    let prefs = connection::Prefs {
        provider: id,
        model,
        key,
        base_url: base_url.as_deref(),
        remove: false,
    };
    let (next, key_change) = connection::save(&current, &prefs, env_active)?;
    match &key_change {
        connection::KeyChange::Store { slot, secret } => keychain::set(slot, secret)?,
        connection::KeyChange::Remove { slot } => keychain::remove(slot),
        connection::KeyChange::Keep => {}
    }
    let after = flash_core::review::review_level(next.get("reviewMode").and_then(Value::as_str));
    write_store(app, next)?;
    engine(app).stop("");
    engine(app).forget();
    refresh(app);
    if after != before {
        engine(app).end(
            "notice",
            json!({
                "title": "Flash asks again",
                "text": "You switched AI, so it checks with you before anything that matters.",
                "left": { "label": "Change", "act": "settings", "page": "ask" },
                "right": { "label": "OK", "act": "dismiss" },
            }),
        );
    }
    Ok(settings(app))
}

/// List a service's models, with the key if one is given or saved for this
/// address. A model name typed by the person is tried even when the service
/// doesn't list models. Unlike the Electron build, it doesn't test which
/// models can see pictures.
async fn inspect_server(
    app: &AppHandle,
    address: &str,
    key: Option<&str>,
    name: Option<&str>,
) -> Result<Value, String> {
    let root = providers::normalize_base_url(address)?;
    let saved = if key.is_none() {
        with_store(app, |s| s.str("customBaseUrl").map(str::to_string))
            .filter(|r| *r == root)
            .and_then(|_| api_key(app, "custom"))
    } else {
        None
    };
    let key = key.map(str::to_string).or(saved);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "No answer from this address.".to_string())?;
    let mut request = client.get(format!("{root}/models"));
    if let Some(key) = &key {
        request = request.bearer_auth(key);
        if presets::is_anthropic(&format!("{root}/")) {
            request = request
                .header("x-api-key", key.as_str())
                .header("anthropic-version", "2023-06-01");
        }
    }
    let listed = match request.send().await {
        Ok(response) if matches!(response.status().as_u16(), 401 | 403) => {
            return Err("The service refused the key. Check it and try again.".into())
        }
        Ok(response) if response.status().is_success() => {
            response.json::<Value>().await.unwrap_or(Value::Null)
        }
        Ok(_) => Value::Null,
        Err(_) if name.is_none() => return Err("No answer from this address.".into()),
        Err(_) => Value::Null,
    };
    let mut ids: Vec<String> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .filter(|id| !id.is_empty() && id.len() <= 200)
        .take(2000)
        .collect();
    ids.sort();
    ids.dedup();
    let mut models: Vec<Value> = Vec::new();
    if let Some(name) = name {
        ids.retain(|id| id != name);
        models.push(json!({ "id": name, "sees": null, "named": true }));
    }
    models.extend(ids.into_iter().map(|id| json!({ "id": id, "sees": null })));
    if models.is_empty() {
        return Err("This server didn’t list any models. Load one, or type its name.".into());
    }
    Ok(json!({ "root": root, "models": models, "open": key.is_none() }))
}

fn open_link(app: &AppHandle, address: &str) -> Result<Value, String> {
    let host = address
        .strip_prefix("https://")
        .map(|r| r.split('/').next().unwrap_or(""));
    if !host.is_some_and(|h| !h.is_empty() && !h.contains('@')) {
        return Err("Flash only opens secure web addresses.".into());
    }
    app.opener()
        .open_url(address, None::<&str>)
        .map_err(|_| "Couldn’t open the link.".to_string())?;
    Ok(Value::Null)
}

async fn permissions(app: &AppHandle, action: &str) -> Value {
    if matches!(action, "askMic" | "mic") && voice::mic_state() == "allow" {
        // macOS asks once. After that the switch is in System Settings.
        voice::ask_mic().await;
        return permission_state();
    }
    let pane = match action {
        "input" if !platform::trusted() => Some("Privacy_Accessibility"),
        "screen" if !platform::request_screen() => Some("Privacy_ScreenCapture"),
        "mic" if voice::mic_state() != "ready" => Some("Privacy_Microphone"),
        _ => None,
    };
    if let Some(pane) = pane {
        let _ = app.opener().open_url(
            format!("x-apple.systempreferences:com.apple.preference.security?{pane}"),
            None::<&str>,
        );
    }
    permission_state()
}

fn arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&Value::Null)
}

async fn bar_invoke(app: &AppHandle, name: &str, args: &[Value]) -> Result<Value, String> {
    match name {
        "voice" => voice::start(app, arg(args, 0).as_bool() == Some(true)).await,
        "testAccess" => {
            tauri::async_runtime::spawn_blocking(|| {
                capture::frame(&capture::Look::default(), false)
            })
            .await
            .map_err(|_| "Flash couldn’t see the screen.".to_string())??;
            refresh(app);
            Ok(permission_state())
        }
        "models" if with_store(app, provider_id) == connection::CHATGPT => {
            chatgpt_models(app, false).await
        }
        "models" => {
            // Only your own server and the services on the "any AI" screen
            // can list more models here.
            let custom = with_store(app, |s| {
                (provider_id(s) == "custom")
                    .then(|| s.str("customBaseUrl").map(str::to_string))
                    .flatten()
            });
            let Some(root) = custom else {
                return Ok(json!([]));
            };
            let found = inspect_server(app, &root, None, None).await?;
            Ok(found["models"].clone())
        }
        "shortcut" => Ok(shortcut_action(
            app,
            arg(args, 0).as_str().unwrap_or(""),
            arg(args, 1).as_str(),
        )),
        "checkUpdates" => {
            engine(app).end(
                "notice",
                json!({
                    "title": "Updates aren’t ready yet",
                    "text": "The Rust build doesn’t update itself yet. Get new versions from the Flash repository.",
                    "right": { "label": "OK", "act": "dismiss" },
                }),
            );
            Ok(Value::Null)
        }
        "history" => Ok(history(app)),
        "task" => {
            let task = find_task(app, arg(args, 0))?;
            let last = {
                let state = app.state::<Tasks>();
                let list = state.0.lock().unwrap();
                list.last().is_some_and(|t| t.at == task.at)
            };
            let mut data = json!(task);
            data["undo"] = json!(last && engine(app).can_undo());
            Ok(data)
        }
        "again" => {
            let request = find_task(app, arg(args, 0))?.request;
            tauri::async_runtime::spawn(engine(app).run(request));
            Ok(Value::Null)
        }
        "undo" => {
            tauri::async_runtime::spawn(engine(app).run("undo this task".into()));
            Ok(Value::Null)
        }
        "clearHistory" => {
            app.state::<Tasks>().0.lock().unwrap().clear();
            engine(app).seen.lock().unwrap().take();
            save_tasks(app);
            Ok(history(app))
        }
        "seen" => {
            let engine = engine(app);
            let seen = engine.seen.lock().unwrap();
            let seen = seen
                .as_ref()
                .ok_or("No picture was sent since Flash opened.")?;
            Ok(json!({
                "picture": seen.shot.url,
                "to": seen.to,
                "at": seen.at,
                "covered": seen.shot.covered.iter().map(|(_, why)| json!(why)).collect::<Vec<_>>(),
            }))
        }
        "stopWaiting" => {
            engine(app).stop_waiting();
            Ok(history(app))
        }
        "apps" => Ok(json!(platform::apps()
            .iter()
            .map(|a| json!({ "id": a.id, "name": a.name }))
            .collect::<Vec<_>>())),
        "report" => copy_report(app).map(|()| Value::Null),
        "flows" => Ok(teach::list(app)),
        "teach" => teach::start(app, arg(args, 0).as_str().unwrap_or("")).map(|()| Value::Null),
        "forgetFlow" => {
            teach::delete(app, arg(args, 0).as_str().unwrap_or(""))?;
            Ok(teach::list(app))
        }
        "plan" => engine(app).plan().await,
        "openSetup" => {
            open_setup(app, arg(args, 0).as_str());
            Ok(Value::Null)
        }
        _ => shared_invoke(app, name, args).await,
    }
}

async fn shared_invoke(app: &AppHandle, name: &str, args: &[Value]) -> Result<Value, String> {
    match name {
        "settings" => Ok(settings(app)),
        "set" => change(
            app,
            arg(args, 0).as_str().unwrap_or(""),
            arg(args, 1).clone(),
        ),
        "connect" => connect(app, arg(args, 0)),
        "permissions" => Ok(permissions(app, arg(args, 0).as_str().unwrap_or("")).await),
        "startAtLogin" => {
            let enabled = arg(args, 0).as_bool().ok_or("Choose on or off.")?;
            let launcher = app.autolaunch();
            let done = if enabled {
                launcher.enable()
            } else {
                launcher.disable()
            };
            done.map_err(|_| "Couldn’t change Open at login.".to_string())?;
            refresh(app);
            Ok(settings(app))
        }
        "openLink" => open_link(app, arg(args, 0).as_str().unwrap_or("")),
        "getKey" => {
            let id = arg(args, 0).as_str().unwrap_or("");
            match presets::find(id)
                .map(|p| p.key_page)
                .or_else(|| providers::find(id).map(|p| p.key_page))
                .filter(|p| !p.is_empty())
            {
                Some(page) => open_link(app, page),
                None => Ok(Value::Null),
            }
        }
        _ => Err(format!("{name} isn’t in the Rust build of Flash yet.")),
    }
}

async fn setup_invoke(app: &AppHandle, name: &str, args: &[Value]) -> Result<Value, String> {
    match name {
        "connector" => {
            let folder = connector_folder(app)?;
            let http = reqwest::Client::builder()
                .build()
                .map_err(|_| "The ChatGPT connector couldn’t be downloaded.".to_string())?;
            let last = Mutex::new(Instant::now() - Duration::from_secs(1));
            codex::install(&folder, &http, |done, total| {
                let mut last = last.lock().unwrap();
                if done < total && last.elapsed() < Duration::from_millis(150) {
                    return;
                }
                *last = Instant::now();
                setup_send(app, "connector", json!({ "done": done, "total": total }));
            })
            .await?;
            Ok(Value::Null)
        }
        "account" => {
            let login = arg(args, 0).as_bool() == Some(true);
            chatgpt_models(app, login).await
        }
        "onDevice" => Err("Running AI on this Mac isn’t in the Rust build of Flash yet.".into()),
        "inspectServer" => {
            let address = arg(args, 0).as_str().unwrap_or("");
            let key = arg(args, 1)
                .as_str()
                .map(str::trim)
                .filter(|k| !k.is_empty());
            let name = arg(args, 2)
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty());
            inspect_server(app, address, key, name).await
        }
        "setup" => match arg(args, 0).as_str().unwrap_or("") {
            "begin" => {
                let start = app.state::<SetupState>().start.lock().unwrap().clone();
                Ok(json!({ "step": start, "sizes": { "width": SETUP.0, "height": SETUP.1 } }))
            }
            "showBar" => {
                show(app);
                Ok(Value::Null)
            }
            "finish" => {
                let mut next = config(app);
                next.insert("onboarded".into(), json!(true));
                next.remove("setupStep");
                write_store(app, next)?;
                if let Some(win) = app.get_webview_window("setup") {
                    let _ = win.close();
                }
                refresh(app);
                show(app);
                Ok(Value::Null)
            }
            "listen" => {
                voice::trial(app);
                Ok(Value::Null)
            }
            "check" => Ok(voice::check(app).await),
            "askSpeech" => {
                voice::ask_speech().await;
                Ok(voice::check(app).await)
            }
            // The System Settings page with the fix. Only these few open.
            "pane" => {
                let address = match arg(args, 1).as_str().unwrap_or("") {
                    "mic" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
                    "speech" => "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
                    "keyboard" => "x-apple.systempreferences:com.apple.Keyboard-Settings.extension",
                    "sound" => "x-apple.systempreferences:com.apple.Sound-Settings.extension",
                    _ => return Ok(Value::Null),
                };
                let _ = app.opener().open_url(address, None::<&str>);
                Ok(Value::Null)
            }
            "quiet" => {
                voice::end_trial(app);
                Ok(Value::Null)
            }
            _ => Ok(Value::Null),
        },
        _ => shared_invoke(app, name, args).await,
    }
}

fn bar_send(app: &AppHandle, name: &str, args: &[Value]) {
    let engine = engine(app);
    match name {
        "resize" => {
            if let (Some(w), Some(h)) = (arg(args, 0).as_f64(), arg(args, 1).as_f64()) {
                if w.is_finite() && h.is_finite() {
                    place_bar(app, w, h);
                }
            }
        }
        "stop" if teach::active(app) => teach::finish(app),
        "stop" => engine.stop(""),
        "keyboard" => {
            if arg(args, 0).as_bool() == Some(true) {
                take_keyboard(app);
            } else {
                let app = app.clone();
                tauri::async_runtime::spawn(async move { release(&app).await });
            }
        }
        "hide" => {
            teach::finish(app);
            engine.stop("");
            hide_bar(app);
        }
        "command" => {
            let Some(input) = arg(args, 0).as_str().filter(|t| !t.trim().is_empty()) else {
                return;
            };
            let input = input.to_string();
            tauri::async_runtime::spawn(engine.run(input));
        }
        "next" => match arg(args, 0).as_str().unwrap_or("") {
            "asks:seen" => {
                let mut next = config(app);
                next.insert("asksLess".into(), json!(true));
                let _ = write_store(app, next);
            }
            "daily:off" => {
                let _ = change(app, "automaticUpdates", json!(false));
            }
            act @ ("retry" | "carry") => {
                let request = engine.request.lock().unwrap().clone();
                if request.is_empty() {
                    return;
                }
                let input = if act == "retry" {
                    request
                } else {
                    format!("Carry on with this request. Part of it may already be done, so look at the screen first: {request}")
                };
                tauri::async_runtime::spawn(engine.run(input));
            }
            other => {
                if let Some(step) = other.strip_prefix("setup:") {
                    open_setup(app, Some(step));
                }
            }
        },
        // Voice, screen frames from the renderer and warming a ChatGPT session
        // belong to features that aren't ported yet.
        _ => {}
    }
}

fn setup_send_from(app: &AppHandle, name: &str, args: &[Value]) {
    let Some(win) = app.get_webview_window("setup") else {
        return;
    };
    match name {
        "step" => {
            if let Some(step) = arg(args, 0).as_str().filter(|s| SETUP_STEPS.contains(s)) {
                if step != "voice" {
                    voice::end_trial(app);
                }
                let mut next = config(app);
                next.insert("setupStep".into(), json!(step));
                if ["practice", "ready"].contains(&step) {
                    next.insert("onboarded".into(), json!(true));
                }
                let _ = write_store(app, next);
            }
        }
        "close" => {
            voice::end_trial(app);
            let _ = win.close();
        }
        "minimize" => {
            let _ = win.minimize();
        }
        _ => {}
    }
}

/// Every call from a window's `sky` bridge arrives here. The window's label
/// decides which names it may use, exactly like Electron's preload lists.
#[tauri::command]
async fn sky(
    app: AppHandle,
    webview_window: tauri::WebviewWindow,
    kind: String,
    name: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    let label = webview_window.label().to_string();
    let result = match (label.as_str(), kind.as_str()) {
        ("bar", "send") if BAR_SEND.contains(&name.as_str()) => {
            bar_send(&app, &name, &args);
            Ok(Value::Null)
        }
        ("bar", "invoke") if BAR_INVOKE.contains(&name.as_str()) => {
            bar_invoke(&app, &name, &args).await
        }
        ("setup", "send") if SETUP_SEND.contains(&name.as_str()) => {
            setup_send_from(&app, &name, &args);
            Ok(Value::Null)
        }
        ("setup", "invoke") if SETUP_INVOKE.contains(&name.as_str()) => {
            setup_invoke(&app, &name, &args).await
        }
        _ => Err("Unknown window.".into()),
    };
    result.map_err(|problem| words(&app, &problem))
}

/// Only the open approval window can use this.
#[tauri::command]
fn review(
    app: AppHandle,
    webview_window: tauri::WebviewWindow,
    kind: String,
    value: Value,
) -> Result<Value, String> {
    review_window::handle(&app, webview_window.label(), &kind, &value)
}

fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let show_item = MenuItem::with_id(app, "show", words(app, "Ask Flash"), true, None::<&str>)?;
    let settings_item =
        MenuItem::with_id(app, "settings", words(app, "Settings…"), true, None::<&str>)?;
    let stop_item = MenuItem::with_id(app, "stop", words(app, "Stop"), true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", words(app, "Quit Flash"), true, None::<&str>)?;
    Menu::with_items(
        app,
        &[&show_item, &settings_item, &stop_item, &separator, &quit],
    )
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id("flash")
        .icon_templated(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/tray.png"
        ))?)
        .tooltip("Flash")
        .menu(&tray_menu(app)?)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => open(app),
            "settings" => {
                show(app);
                ui(app, "open", json!("main"));
            }
            "stop" => engine(app).stop(""),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

pub fn run() {
    // Before any other thread starts: keep keys out of apps Flash opens.
    let env = store::take_provider_environment();
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .on_window_event(|window, event| {
            if window.label() == "bar" && matches!(event, tauri::WindowEvent::Moved(_)) {
                bar_moved(window.app_handle());
            }
            if window.label() == "bar" && matches!(event, tauri::WindowEvent::Focused(false)) {
                refuse_keyboard(window.app_handle());
            }
        })
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![LOGIN_FLAG]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(Marks {
            generation: AtomicU64::new(0),
            pointer: AtomicBool::new(false),
        })
        .manage(Escape {
            last: Mutex::new(None),
        })
        .manage(SetupState::default())
        .manage(voice::Voice::default())
        .manage(modifiers::Modifiers::default())
        .manage(BarPlace::default())
        .manage(Tasks::default())
        .manage(teach::Teaching::default())
        .manage(review_window::Reviews::default())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            let dir = app.path().app_config_dir()?;
            app.manage(Mutex::new(Store::open(dir, env)));
            app.manage(Arc::new(Engine::new(handle.clone())));
            load_tasks(&handle);
            teach::load(&handle);
            build_windows(&handle)?;
            tray(&handle)?;
            let shortcut = current_shortcut(&handle);
            if register_shortcut(&handle, &shortcut).is_err() && shortcut != DEFAULT_SHORTCUT {
                let _ = register_shortcut(&handle, DEFAULT_SHORTCUT);
            }
            modifiers::watch(&handle);
            let watched = handle.clone();
            platform::on_front_change(move || front_changed(&watched));
            // Flash waits in the menu bar until the shortcut. Only setup opens
            // by itself, or the bar when macOS can't show Flash the shortcut.
            let ready = with_store(&handle, |s| s.flag("onboarded").unwrap_or(false));
            let deaf = modifiers::target(&handle) != 0 && !platform::trusted();
            if !std::env::args().any(|a| a == LOGIN_FLAG) && (!ready || deaf) {
                open(&handle);
            }
            eprintln!(
                "flash: running in the menu bar, {} opens and closes it",
                current_shortcut(&handle)
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![sky, review])
        .run(tauri::generate_context!())
        .expect("error while running Flash");
}
