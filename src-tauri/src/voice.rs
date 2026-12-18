//! Voice: the bar records the microphone in its web view and sends 20 ms
//! blocks here. On a Mac they are turned into text by the Mac itself, on
//! this Mac only. Nothing is recorded to disk, and no sound is sent anywhere.

#[cfg(target_os = "macos")]
mod apple;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

/// What a recognizer heard.
pub enum Heard {
    /// The words so far, while someone is still speaking.
    Partial(String),
    /// Everything that was said. Empty when it was only noise.
    Final(String),
    Failed(String),
}

pub enum Command {
    Audio(Vec<u8>),
    /// Forget what is being said, for example while a request runs.
    Pause,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Permission {
    Ready,
    /// macOS hasn't asked yet.
    Ask,
    /// Turned off in System Settings.
    Off,
    /// Not allowed on this Mac, for example by a school or company.
    Restricted,
}

impl Permission {
    /// The names the pages use.
    fn name(self) -> &'static str {
        match self {
            Permission::Ready => "ready",
            Permission::Ask => "allow",
            Permission::Off => "settings",
            Permission::Restricted => "restricted",
        }
    }
}

#[derive(Default)]
pub struct Voice {
    session: Mutex<Option<Session>>,
    /// Counts sessions, so a stopped one can't report anything.
    count: AtomicU64,
    /// The next session is setup's try-out, not a request.
    trial: AtomicBool,
}

struct Session {
    id: u64,
    trial: bool,
    commands: Sender<Command>,
}

fn voice(app: &AppHandle) -> &Voice {
    app.state::<Voice>().inner()
}

const MIC_OFF: &str = "Flash can’t use the microphone. Turn it on for Flash in System Settings › Privacy & Security › Microphone.";
const SPEECH_OFF: &str = "Flash can’t turn speech into text. Turn on Speech Recognition for Flash in System Settings › Privacy & Security, then try again.";

#[cfg(target_os = "macos")]
pub fn mic_state() -> &'static str {
    apple::mic().name()
}

#[cfg(not(target_os = "macos"))]
pub fn mic_state() -> &'static str {
    "restricted"
}

/// Asks macOS for the microphone if it hasn't asked before.
#[cfg(target_os = "macos")]
pub async fn ask_mic() {
    if apple::mic() == Permission::Ask {
        apple::ask_mic().await;
    }
}

#[cfg(not(target_os = "macos"))]
pub async fn ask_mic() {}

/// Both permissions voice needs: the microphone, then speech recognition.
#[cfg(target_os = "macos")]
async fn allowed(ask: bool) -> Result<(), String> {
    match apple::mic() {
        Permission::Ready => {}
        Permission::Ask if ask => {
            if !apple::ask_mic().await {
                return Err(MIC_OFF.into());
            }
        }
        _ => return Err(MIC_OFF.into()),
    }
    match apple::speech() {
        Permission::Ready => Ok(()),
        Permission::Ask if ask => {
            if apple::ask_speech().await {
                Ok(())
            } else {
                Err(SPEECH_OFF.into())
            }
        }
        _ => Err(SPEECH_OFF.into()),
    }
}

#[cfg(not(target_os = "macos"))]
async fn allowed(_ask: bool) -> Result<(), String> {
    Err("Voice works on a Mac for now. Type your request instead.".into())
}

#[cfg(target_os = "macos")]
fn listen(
    locale: Option<String>,
    hints: Vec<String>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    apple::listen(locale, hints, heard)
}

#[cfg(not(target_os = "macos"))]
fn listen(
    _locale: Option<String>,
    _hints: Vec<String>,
    _heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    Err("Voice works on a Mac for now. Type your request instead.".into())
}

/// The language to listen for. Automatic follows the Mac's own settings.
fn locale(language: &str) -> Option<String> {
    match language {
        "auto" | "" => None,
        "en" => Some("en-US".into()),
        "es" => Some("es-ES".into()),
        other => Some(other.to_string()),
    }
}

/// Setup's try-out: the bar listens, and what it hears goes to setup only.
pub fn trial(app: &AppHandle) {
    stop(app);
    voice(app).trial.store(true, Ordering::SeqCst);
    crate::ui(app, "listen", Value::Null);
}

/// The try-out is over.
pub fn end_trial(app: &AppHandle) {
    let v = voice(app);
    v.trial.store(false, Ordering::SeqCst);
    let trial = v.session.lock().unwrap().as_ref().is_some_and(|s| s.trial);
    if trial {
        stop(app);
        crate::ui(app, "reset", Value::Null);
    }
}

/// The bar wants to listen. Answers how to record, or null when it shouldn't.
pub async fn start(app: &AppHandle, automatic: bool) -> Result<Value, String> {
    let v = voice(app);
    let trial = v.trial.load(Ordering::SeqCst);
    if !trial {
        if crate::with_store(app, |s| s.flag("voice")) == Some(false) {
            return Ok(Value::Null);
        }
        if !crate::configured(app) {
            crate::open_setup(app, Some("ai"));
            return Ok(Value::Null);
        }
    }
    // Opening at login never greets anyone with a question or a problem.
    if let Err(message) = allowed(!automatic).await {
        if trial {
            crate::setup_send(app, "heard", json!({ "failed": true, "reason": message }));
        }
        return if automatic {
            Ok(Value::Null)
        } else {
            Err(message)
        };
    }
    stop(app);
    let (language, name) = crate::with_store(app, |s| {
        (
            s.str("language").unwrap_or("auto").to_string(),
            crate::call_name(s),
        )
    });
    let id = v.count.fetch_add(1, Ordering::SeqCst) + 1;
    let hints = name.into_iter().collect();
    let handle = app.clone();
    let heard: Arc<dyn Fn(Heard) + Send + Sync> =
        Arc::new(move |words| on_heard(&handle, id, trial, words));
    let locale = locale(&language);
    let started = tauri::async_runtime::spawn_blocking(move || listen(locale, hints, heard))
        .await
        .map_err(|_| "Voice couldn’t start.".to_string())
        .and_then(|r| r);
    let commands = match started {
        Ok(commands) => commands,
        Err(message) => {
            if trial {
                crate::setup_send(app, "heard", json!({ "failed": true, "reason": message }));
            }
            return Err(message);
        }
    };
    *v.session.lock().unwrap() = Some(Session {
        id,
        trial,
        commands,
    });
    Ok(json!({ "capture": false, "rate": flash_core::speech::RATE }))
}

/// One 20 ms block from the bar.
pub fn audio(app: &AppHandle, block: Vec<u8>) {
    let session = voice(app).session.lock().unwrap();
    let Some(session) = session.as_ref() else {
        return;
    };
    // Nothing said while a request runs is a new request.
    let busy = !session.trial && crate::engine::engine(app).busy.load(Ordering::SeqCst);
    let command = if busy {
        Command::Pause
    } else {
        Command::Audio(block)
    };
    let _ = session.commands.send(command);
}

/// Stop listening. Words still on their way are dropped.
pub fn stop(app: &AppHandle) {
    voice(app).session.lock().unwrap().take();
}

fn current(app: &AppHandle, id: u64) -> bool {
    voice(app)
        .session
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.id == id)
}

fn on_heard(app: &AppHandle, id: u64, trial: bool, words: Heard) {
    if !current(app, id) {
        return;
    }
    if trial {
        match words {
            Heard::Final(text) => {
                let text = flash_core::speech::tidy(&text);
                let language =
                    crate::with_store(app, |s| s.str("language").unwrap_or("auto").to_string());
                let scroll = flash_core::commands::local(&text, &language, true)
                    .is_some_and(|step| step.action == "scroll")
                    || flash_core::speech::asks_to_scroll_down(&text);
                crate::setup_send(app, "heard", json!({ "text": text, "scroll": scroll }));
            }
            Heard::Failed(reason) => {
                crate::setup_send(app, "heard", json!({ "failed": true, "reason": reason }));
            }
            Heard::Partial(_) => {}
        }
        return;
    }
    let engine = crate::engine::engine(app);
    match words {
        Heard::Partial(text) => crate::ui(app, "partial", json!(text)),
        Heard::Final(text) => {
            let text = flash_core::speech::tidy(&text);
            if engine.busy.load(Ordering::SeqCst) {
                return;
            }
            if text.is_empty() {
                crate::ui(app, "partial", json!(""));
                engine.end(
                    "missed",
                    json!("Didn’t catch that. Say it again, or type it."),
                );
                return;
            }
            crate::ui(app, "partial", json!(text));
            tauri::async_runtime::spawn(engine.run(text));
        }
        Heard::Failed(reason) => {
            crate::ui(app, "partial", json!(""));
            engine.end("note", json!(format!("Voice: {reason}")));
        }
    }
}

/// Only the bar may use the microphone, and only while voice is on.
pub fn may_record(app: &AppHandle) -> bool {
    voice(app).trial.load(Ordering::SeqCst)
        || crate::with_store(app, |s| s.flag("voice")) != Some(false)
}
