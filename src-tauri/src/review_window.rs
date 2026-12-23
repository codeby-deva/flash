//! The question Flash asks before anything that matters. Port of `approve`
//! in `app/controls/review.js`. Only this window can answer, only with a real
//! click or the global shortcut, and only after its text was read to the end
//! and it has been on screen for a moment. No timer or model can approve.

use flash_core::review::{Marker, Question};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const SHORTCUT: &str = "CommandOrControl+Shift+Enter";
const WIDTH: f64 = 352.0;
const WAIT: Duration = Duration::from_secs(24);
/// A click that was already on its way shouldn't answer a new question.
const SETTLE: Duration = Duration::from_millis(400);

pub const BRIDGE: &str = include_str!("../bridge/review.js");

struct Pending {
    label: String,
    data: Value,
    reply: Option<oneshot::Sender<bool>>,
    ready: Option<Instant>,
    read: bool,
}

#[derive(Default)]
pub struct Reviews {
    pending: Mutex<Option<Pending>>,
    counter: Mutex<u64>,
}

fn reviews(app: &AppHandle) -> &Reviews {
    app.state::<Reviews>().inner()
}

pub fn reviewing(app: &AppHandle) -> bool {
    reviews(app).pending.lock().unwrap().is_some()
}

fn finish(app: &AppHandle, answer: bool) {
    let pending = reviews(app).pending.lock().unwrap().take();
    let Some(mut pending) = pending else { return };
    if let Some(reply) = pending.reply.take() {
        let _ = reply.send(answer && pending.ready.is_some());
    }
    let _ = app.global_shortcut().unregister(SHORTCUT);
    if let Some(window) = app.get_webview_window(&pending.label) {
        let _ = window.destroy();
    }
    crate::ui(app, "review", json!(false));
}

/// Close any open question without allowing it.
pub fn dismiss(app: &AppHandle) {
    finish(app, false);
}

pub async fn approve(
    app: &AppHandle,
    question: Question,
    picture: Option<(String, Option<Marker>)>,
    signal: CancellationToken,
) -> bool {
    if signal.is_cancelled() || reviewing(app) {
        return false;
    }
    let label = {
        let mut counter = reviews(app).counter.lock().unwrap();
        *counter += 1;
        format!("review-{}", *counter)
    };
    let (picture, marker) = match picture {
        Some((p, m)) if question.click => (Some(p), m),
        _ => (None, None),
    };
    let data = json!({
        "title": question.title,
        "details": question.details,
        "no": question.no,
        "yes": question.yes,
        "how": question.how,
        "spoken": question.spoken,
        "picture": picture,
        "marker": marker,
        "locale": crate::with_store(app, crate::ui_language),
        "platform": std::env::consts::OS.replace("macos", "darwin"),
        "waiting": crate::words(app, "Waiting for you"),
        "stop": crate::words(app, "Stop"),
        "scroll": crate::words(app, "Scroll to the end first"),
    });
    let (tx, rx) = oneshot::channel();
    *reviews(app).pending.lock().unwrap() = Some(Pending {
        label: label.clone(),
        data,
        reply: Some(tx),
        ready: None,
        read: false,
    });
    let (x, y) = crate::below_bar(app, WIDTH);
    let built =
        WebviewWindowBuilder::new(app, &label, WebviewUrl::App("controls/review.html".into()))
            .title("Flash")
            .inner_size(WIDTH, 200.0)
            .position(x, y)
            .decorations(false)
            .transparent(true)
            .resizable(false)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .focusable(false)
            .focused(false)
            .content_protected(true)
            .visible(false)
            .initialization_script(BRIDGE)
            .on_permission_request(crate::no_media)
            .build();
    if built.is_err() {
        finish(app, false);
        return false;
    }
    let answer = tokio::select! {
        answer = rx => answer.unwrap_or(false),
        _ = signal.cancelled() => false,
        _ = tokio::time::sleep(WAIT) => false,
    };
    finish(app, answer);
    answer && !signal.is_cancelled()
}

/// Messages from the review window. Anything from another window is refused.
pub fn handle(app: &AppHandle, from: &str, kind: &str, value: &Value) -> Result<Value, String> {
    let state = reviews(app);
    let mut pending = state.pending.lock().unwrap();
    let Some(p) = pending.as_mut().filter(|p| p.label == from) else {
        return Err("Unknown window.".into());
    };
    match kind {
        "proposal" => Ok(p.data.clone()),
        "painted" if p.ready.is_none() => {
            let height = value.as_f64().filter(|h| h.is_finite()).unwrap_or(200.0);
            if let Some(window) = app.get_webview_window(from) {
                let (_, max) = crate::work_area_height(app);
                let tall = (height.ceil()).clamp(120.0, max - 24.0);
                let _ = window.set_size(tauri::LogicalSize::new(WIDTH, tall));
                let _ = window.show();
            }
            p.ready = Some(Instant::now());
            drop(pending);
            crate::ui(app, "review", json!(true));
            let handle = app.clone();
            let label = from.to_string();
            let _ = app
                .global_shortcut()
                .on_shortcut(SHORTCUT, move |_, _, event| {
                    if event.state != tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        return;
                    }
                    let allowed = {
                        let pending = reviews(&handle).pending.lock().unwrap();
                        pending.as_ref().is_some_and(|p| p.label == label && p.read)
                    };
                    if allowed {
                        finish(&handle, true);
                    }
                });
            Ok(Value::Null)
        }
        "read" => {
            p.read = true;
            Ok(Value::Null)
        }
        "answer" => {
            let settled = p.read && p.ready.is_some_and(|at| at.elapsed() >= SETTLE);
            drop(pending);
            match value {
                Value::Bool(true) if settled => finish(app, true),
                Value::Bool(true) => {}
                Value::String(s) if s == "stop" => {
                    finish(app, false);
                    crate::engine::engine(app).stop("");
                }
                _ => finish(app, false),
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}
