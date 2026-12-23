//! Voice: Flash records the microphone itself, not in a web page, so it
//! keeps listening while the bar is hidden. On a Mac the sound is turned into
//! text by the Mac itself, on this Mac only, unless the person chose Apple's
//! online recognition for a language the Mac has no model for. Nothing is
//! recorded to disk.
//!
//! Problems travel as short codes (mic-off, no-model, ...) that the pages
//! explain with a way to fix each one.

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
    /// How loud it is right now, from 0 to 1.
    Level(f64),
}

pub enum Command {
    /// Sound from the microphone, at its own rate.
    Samples(Vec<f32>),
    Stop,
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

impl Drop for Session {
    /// Releases the microphone.
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
    }
}

fn voice(app: &AppHandle) -> &Voice {
    app.state::<Voice>().inner()
}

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

/// Asks macOS about speech recognition if it hasn't asked before.
#[cfg(target_os = "macos")]
pub async fn ask_speech() {
    if apple::speech() == Permission::Ask {
        apple::ask_speech().await;
    }
}

#[cfg(not(target_os = "macos"))]
pub async fn ask_speech() {}

/// The problem with a permission, such as "mic-off".
fn refused(kind: &str, p: Permission) -> String {
    let how = match p {
        Permission::Ask => "ask",
        Permission::Restricted => "restricted",
        _ => "off",
    };
    format!("{kind}-{how}")
}

/// Both permissions voice needs: the microphone, then speech recognition.
#[cfg(target_os = "macos")]
async fn allowed(ask: bool) -> Result<(), String> {
    match apple::mic() {
        Permission::Ready => {}
        Permission::Ask if ask => {
            if !apple::ask_mic().await {
                return Err("mic-off".into());
            }
        }
        p => return Err(refused("mic", p)),
    }
    match apple::speech() {
        Permission::Ready => Ok(()),
        Permission::Ask if ask => {
            if apple::ask_speech().await {
                Ok(())
            } else {
                Err("speech-off".into())
            }
        }
        p => Err(refused("speech", p)),
    }
}

#[cfg(not(target_os = "macos"))]
async fn allowed(_ask: bool) -> Result<(), String> {
    Err("no-voice".into())
}

#[cfg(target_os = "macos")]
fn listen(
    locale: Option<String>,
    online: bool,
    hints: Vec<String>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    apple::listen(locale, online, hints, heard)
}

#[cfg(not(target_os = "macos"))]
fn listen(
    _locale: Option<String>,
    _online: bool,
    _hints: Vec<String>,
    _heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    Err("no-voice".into())
}

/// The languages Flash can listen for, as the Mac names them.
const LANGUAGES: [(&str, &str); 2] = [("en", "en-US"), ("es", "es-ES")];

/// Everything voice needs, checked one by one, and the first problem.
#[cfg(target_os = "macos")]
pub async fn check(app: &AppHandle) -> Value {
    let (language, online) = crate::with_store(app, |s| {
        (crate::language(s), s.flag("voiceOnline").unwrap_or(false))
    });
    let (mic, speech) = (apple::mic(), apple::speech());
    let wanted = locale(&language);
    let found = tauri::async_runtime::spawn_blocking(move || {
        let model = apple::model(wanted.as_deref());
        let base = |id: &str| id.split(['-', '_']).next().unwrap_or("").to_string();
        let current = model.as_ref().map(|m| base(&m.id)).unwrap_or_default();
        // Other languages this Mac already has a model for.
        let others: Vec<&str> = LANGUAGES
            .iter()
            .filter(|(id, _)| *id != current)
            .filter(|(_, locale)| apple::model(Some(locale)).is_some_and(|m| m.on_device))
            .map(|(id, _)| *id)
            .collect();
        (model, apple::has_input(), others)
    })
    .await;
    let Ok((model, input, others)) = found else {
        return json!({ "problem": "engine" });
    };
    let problem = if mic != Permission::Ready {
        Some(refused("mic", mic))
    } else if speech != Permission::Ready {
        Some(refused("speech", speech))
    } else if !input {
        Some("no-input".into())
    } else {
        match &model {
            None => Some("no-language".to_string()),
            Some(m) if !m.on_device && !online => Some("no-model".into()),
            Some(m) if !m.on_device && !m.available => Some("unavailable".into()),
            Some(_) => None,
        }
    };
    json!({
        "problem": problem,
        "mic": mic.name(),
        "speech": speech.name(),
        "input": input,
        "language": model.as_ref().map(|m| json!({ "id": m.id, "name": m.name })),
        "onDevice": model.as_ref().is_some_and(|m| m.on_device),
        "online": online,
        "others": others,
    })
}

#[cfg(not(target_os = "macos"))]
pub async fn check(_app: &AppHandle) -> Value {
    json!({ "problem": "no-voice" })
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
    if let Err(problem) = allowed(!automatic).await {
        return Ok(trouble(app, trial, automatic, problem));
    }
    stop(app);
    let (language, online, name) = crate::with_store(app, |s| {
        (
            crate::language(s),
            s.flag("voiceOnline").unwrap_or(false),
            crate::call_name(s),
        )
    });
    let id = v.count.fetch_add(1, Ordering::SeqCst) + 1;
    // Names that speech recognition often gets wrong.
    let mut hints: Vec<String> = ["Flash", "Claude", "Claude Code", "YouTube", "Discord"]
        .map(String::from)
        .into();
    hints.extend(name);
    let handle = app.clone();
    let heard: Arc<dyn Fn(Heard) + Send + Sync> =
        Arc::new(move |words| on_heard(&handle, id, trial, words));
    let locale = locale(&language);
    let started =
        tauri::async_runtime::spawn_blocking(move || listen(locale, online, hints, heard))
            .await
            .map_err(|_| "engine".to_string())
            .and_then(|r| r);
    let commands = match started {
        Ok(commands) => commands,
        Err(problem) => return Ok(trouble(app, trial, automatic, problem)),
    };
    *v.session.lock().unwrap() = Some(Session {
        id,
        trial,
        commands,
    });
    // People who talk keep typing in their own app.
    if !trial {
        crate::release(app).await;
    }
    // The page doesn't record: Flash already is.
    Ok(json!({ "capture": false, "native": true }))
}

/// Voice can't start. Setup's try-out shows how to fix it; the bar offers to
/// open that. Opening at login stays quiet.
fn trouble(app: &AppHandle, trial: bool, automatic: bool, problem: String) -> Value {
    if trial {
        crate::setup_send(app, "heard", json!({ "failed": true, "problem": problem }));
        return Value::Null;
    }
    if automatic {
        return Value::Null;
    }
    json!({ "problem": problem })
}

/// Read an answer aloud, if someone turned that on.
pub fn say(app: &AppHandle, text: &str) {
    let (on, language) = crate::with_store(app, |s| {
        (s.flag("speak").unwrap_or(false), crate::language(s))
    });
    if !on {
        return;
    }
    // Two or three sentences are enough to listen to.
    let text: String = crate::words(app, text)
        .replace("**", "")
        .chars()
        .take(400)
        .collect::<String>()
        .trim()
        .to_string();
    #[cfg(target_os = "macos")]
    apple::say(app, text, locale(&language));
    #[cfg(not(target_os = "macos"))]
    let _ = (text, language);
}

/// Stop reading aloud.
pub fn hush(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    apple::hush(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

fn speaking() -> bool {
    #[cfg(target_os = "macos")]
    return apple::speaking();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Flash is listening right now.
pub fn active(app: &AppHandle) -> bool {
    voice(app).session.lock().unwrap().is_some()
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
                let language = crate::with_store(app, crate::language);
                let scroll = flash_core::commands::local(&text, &language, true)
                    .is_some_and(|step| step.action == "scroll")
                    || flash_core::speech::asks_to_scroll_down(&text);
                crate::setup_send(app, "heard", json!({ "text": text, "scroll": scroll }));
            }
            Heard::Failed(reason) => {
                crate::setup_send(app, "heard", json!({ "failed": true, "reason": reason }));
            }
            Heard::Partial(_) | Heard::Level(_) => {}
        }
        return;
    }
    let engine = crate::engine::engine(app);
    // While a request runs, nothing said is a new one. Flash's own voice isn't
    // one either.
    let busy = engine.busy.load(Ordering::SeqCst) || speaking();
    match words {
        Heard::Level(level) => crate::ui(app, "level", json!(if busy { 0.0 } else { level })),
        Heard::Partial(_) if busy => {}
        Heard::Partial(text) => crate::ui(app, "partial", json!(text)),
        Heard::Final(text) => {
            let text = flash_core::speech::tidy(&text);
            if busy {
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
