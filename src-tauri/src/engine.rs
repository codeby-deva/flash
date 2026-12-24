//! Running a request: built-in commands, the model loop, and every desktop
//! step with its takeover checks and approvals. Port of `run`, `execute`,
//! `finish`, `stop` and `connect` in `app/main.js`, the checks in
//! `app/controls/guard.js` and the loop in `app/chat-completions.js`.

mod act;
mod ask;
mod chatgpt;
mod flow;
mod watch;

use crate::{capture, platform, review_window, ui};
use flash_core::picture::{self, Scale};
use flash_core::{
    agent::{self, MAX_TURNS, MOVED},
    asks::Ask,
    commands::{validate_with, Step},
    cost::{cost, needs_hand},
    providers,
    review::{self, asks, mutates, needs_review, patch_matches, review_level},
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

pub const PAUSED_TAKEOVER: &str = "Paused · You took control";
const STALE: &str = "Paused · The target changed. Ask again.";
const UNCERTAIN: &str =
    "No visible change. Inspect the next image. Do not repeat this input or assume it worked.";
const UNCERTAIN_CLICK: &str = "No visible change near the click. Inspect the new image for effects elsewhere. Do not repeat the click or assume it worked.";
const PRACTICED: &str = "Practice mode: Flash showed you what it would do and clicked nothing. Turn it off in Settings → More.";
const CHANGED: &str = "The screen changed. Check the result in the new image before continuing.";

/// What Flash remembers between the steps of one request.
#[derive(Default)]
pub struct Guard {
    /// The picture the next steps are judged against.
    observation: Option<String>,
    /// Set when a picture was taken for a new look, cleared after an action.
    fresh: bool,
    attempt: Option<String>,
    retry: Option<String>,
    pub unverified: bool,
    pub unverified_click: bool,
    /// What Flash typed and where, so “Send” can quote the exact words.
    typed: Option<(String, String, Instant)>,
    typed_before: bool,
}

/// The last picture an AI got. In memory only.
pub struct Seen {
    pub shot: capture::Shot,
    pub to: String,
    pub at: u64,
}

/// One request, from start to end.
#[derive(Default)]
pub struct Job {
    /// The app it's about. It stays the same when the person goes elsewhere.
    pub target: Option<platform::FrontApp>,
    /// Presses of the person's keys and buttons when Flash last did something.
    hands: Option<(u64, Instant)>,
    /// Where Flash's pointer is.
    pointer: Option<platform::Point>,
    /// Another window covers the place, so the pointer isn't shown.
    unseen: bool,
    started: Option<Instant>,
    pub task: flash_core::history::Task,
    /// Installed apps the request names. They can be opened like the listed ones.
    pub apps: Vec<String>,
    /// What can be put back, and how many steps can't.
    undo: Vec<act::Back>,
    lasting: usize,
    /// What the person's own words already said to send or press.
    told: flash_core::told::Told,
    /// A page took too long. Flash doesn't wait for it again.
    tired: bool,
}

pub struct Engine {
    pub app: AppHandle,
    pub epoch: AtomicU64,
    pub busy: AtomicBool,
    pub acted: AtomicBool,
    token: Mutex<CancellationToken>,
    guard: Mutex<Guard>,
    locals: Mutex<flash_core::commands::LocalCommands>,
    history: Mutex<Vec<Value>>,
    pub job: Mutex<Job>,
    pub seen: Mutex<Option<Seen>>,
    pub waiting: Mutex<Option<watch::Waiting>>,
    pub request: Mutex<String>,
    /// The app in front before the bar opened, to hand the keyboard back.
    pub previous: Mutex<Option<platform::FrontApp>>,
    armed: AtomicU64,
    http: reqwest::Client,
    /// The ChatGPT conversation through Codex, kept between requests.
    chatgpt: tokio::sync::Mutex<Option<chatgpt::Session>>,
    /// How simply to ask each address and model, from what it refused before.
    plain: Mutex<std::collections::HashMap<String, u8>>,
}

fn signature(step: &Step) -> String {
    if step.is_click() {
        return format!(
            "{}@{:?},{:?}",
            step.action,
            step.x.map(|v| v.round()),
            step.y.map(|v| v.round())
        );
    }
    if step.action == "scroll" {
        return format!("scroll:{:?}", step.dy);
    }
    format!("{}:{}", step.action, step.text())
}

fn doing(step: &Step) -> String {
    if step.action == "open" {
        let mut name = step.text().trim_start_matches("https://").to_string();
        if let Some(first) = name.get(0..1) {
            name.replace_range(0..1, &first.to_uppercase());
        }
        return format!("Opening {name}");
    }
    match step.action.as_str() {
        "move" => "Moving the mouse",
        "click" | "double_click" | "right_click" => "Clicking",
        "type" => "Typing",
        "press" => "Pressing keys",
        "scroll" => "Scrolling",
        "copy_region" => "Taking a screenshot",
        "record" => "Recording",
        _ => "Working",
    }
    .to_string()
}

impl Engine {
    pub fn new(app: AppHandle) -> Self {
        Engine {
            app,
            epoch: AtomicU64::new(0),
            busy: AtomicBool::new(false),
            acted: AtomicBool::new(false),
            token: Mutex::new(CancellationToken::new()),
            guard: Mutex::new(Guard::default()),
            locals: Mutex::new(Default::default()),
            history: Mutex::new(Vec::new()),
            job: Mutex::new(Job::default()),
            seen: Mutex::new(None),
            waiting: Mutex::new(None),
            request: Mutex::new(String::new()),
            previous: Mutex::new(None),
            armed: AtomicU64::new(0),
            http: reqwest::Client::builder()
                // Like `redirect: "error"`: a key is never forwarded elsewhere.
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(90))
                .build()
                .expect("http client"),
            chatgpt: tokio::sync::Mutex::new(None),
            plain: Mutex::new(Default::default()),
        }
    }

    fn signal(&self) -> CancellationToken {
        self.token.lock().unwrap().clone()
    }

    fn current(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn status(&self, text: &str) {
        ui(&self.app, "status", json!(text));
    }

    /// Show how a request ended: done, reply, paused, missed, note or notice.
    pub fn end(&self, kind: &str, data: Value) {
        if let (true, Some(text)) = (["reply", "done"].contains(&kind), data.as_str()) {
            crate::voice::say(&self.app, text);
        }
        let mut payload = json!({ "kind": kind });
        if kind == "notice" {
            payload["notice"] = data;
        } else {
            payload["text"] = data;
        }
        ui(&self.app, "end", payload);
    }

    /// Stop everything in progress. Nothing already sent can be undone.
    pub fn cancel(&self) {
        {
            let mut token = self.token.lock().unwrap();
            token.cancel();
            *token = CancellationToken::new();
        }
        *self.guard.lock().unwrap() = Guard::default();
        self.armed.store(0, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        ui(&self.app, "cancel", Value::Null);
        crate::clear_overlay(&self.app);
    }

    pub fn stop(&self, message: &str) {
        self.close("stopped");
        crate::voice::hush(&self.app);
        crate::voice::stop(&self.app);
        self.locals.lock().unwrap().reset();
        self.cancel();
        review_window::dismiss(&self.app);
        self.busy.store(false, Ordering::SeqCst);
        crate::watch_escape(&self.app, false);
        ui(&self.app, "reset", Value::Null);
        if !message.is_empty() {
            self.problem(message);
        }
    }

    /// A request didn't work. Unlike Stop, listening goes on, so the next
    /// request can simply be said.
    fn failed(&self, message: &str) {
        self.close(if message.starts_with("Paused") {
            "paused"
        } else {
            "failed"
        });
        self.locals.lock().unwrap().reset();
        self.cancel();
        review_window::dismiss(&self.app);
        self.busy.store(false, Ordering::SeqCst);
        crate::watch_escape(&self.app, false);
        ui(&self.app, "busy", json!(false));
        ui(&self.app, "release", Value::Null);
        if !message.is_empty() {
            self.problem(message);
        }
    }

    pub fn problem(&self, message: &str) {
        if message == "Action cancelled" {
            return self.end(
                "notice",
                json!({
                    "title": "Cancelled",
                    "text": "Flash didn’t do it.",
                    "right": { "label": "OK", "act": "dismiss" },
                }),
            );
        }
        if message == PAUSED_TAKEOVER {
            // They know, so there's nothing to say.
            return ui(&self.app, "reset", Value::Null);
        }
        if let Some(rest) = message.strip_prefix("Paused · ") {
            return self.end(
                "notice",
                json!({
                    "title": "Paused",
                    "text": rest,
                    "left": { "label": "Stop", "act": "dismiss" },
                    "right": { "label": "Carry on", "act": "carry" },
                }),
            );
        }
        self.end(
            "notice",
            json!({
                "title": "That didn’t work",
                "text": message,
                "right": { "label": "OK", "act": "dismiss" },
            }),
        );
    }

    fn finish(&self, message: &str, kind: &str) {
        let (message, kind) = {
            let guard = self.guard.lock().unwrap();
            if guard.unverified || guard.unverified_click {
                (
                    "Flash couldn’t tell whether that worked. Check the screen.".to_string(),
                    "notice",
                )
            } else {
                (message.to_string(), kind)
            }
        };
        self.close(if kind == "reply" { "answered" } else { "done" });
        self.armed.store(0, Ordering::SeqCst);
        self.busy.store(false, Ordering::SeqCst);
        if kind == "notice" {
            self.end(
                "notice",
                json!({ "title": "Check the result", "text": message, "right": { "label": "OK", "act": "dismiss" } }),
            );
        } else {
            self.end(kind, json!(message));
        }
        ui(&self.app, "busy", json!(false));
        crate::watch_escape(&self.app, false);
        ui(&self.app, "release", Value::Null);
        crate::pointer_leaves(&self.app);
    }

    /// The person is back in charge: the bar has focus, or they are typing.
    fn taken_over(&self) -> bool {
        if crate::bar_focused(&self.app) {
            return true;
        }
        if !platform::typing() {
            return false;
        }
        // Typing in another app is what working in the background is for, and
        // Command is how people get there.
        let background = crate::with_store(&self.app, |s| s.flag("background") != Some(false));
        !(background && (platform::command_held() || self.away().is_some()))
    }

    fn check(&self, token: u64) -> Result<(), String> {
        if token != self.current() || self.signal().is_cancelled() {
            return Err("Cancelled".into());
        }
        if self.taken_over() {
            return Err(PAUSED_TAKEOVER.into());
        }
        Ok(())
    }

    /// The person takes over. Nothing more is sent, and the bar is as before.
    pub fn pause(&self) {
        self.failed(PAUSED_TAKEOVER);
    }

    /// Watch for a takeover while a model decides. Typing or focusing the bar
    /// interrupts the request.
    fn arm(self: &Arc<Self>) {
        let id = self.armed.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        let token = self.current();
        tauri::async_runtime::spawn(async move {
            loop {
                sleep(Duration::from_millis(45)).await;
                if me.armed.load(Ordering::SeqCst) != id || me.current() != token {
                    return;
                }
                if me.taken_over() {
                    me.pause();
                    return;
                }
            }
        });
    }

    fn disarm(&self) {
        self.armed.fetch_add(1, Ordering::SeqCst);
    }

    /// Start a typed request from the bar.
    pub async fn run(self: Arc<Self>, input: String) {
        self.acted.store(false, Ordering::SeqCst);
        *self.request.lock().unwrap() = input.clone();
        let (language, name) =
            crate::with_store(&self.app, |s| (crate::language(s), crate::call_name(s)));
        let input = flash_core::commands::without_name(&input, name.as_deref());
        let step =
            self.locals
                .lock()
                .unwrap()
                .matches(&input, &language, cfg!(target_os = "macos"));
        let installed = act::blocking(crate::installed::names)
            .await
            .unwrap_or_default();
        let step = step.or_else(|| {
            flash_core::names::opens(&input, &installed).map(|app| Step::with_text("open", &app))
        });
        let asked = flash_core::asks::parse(&input);
        let flow = crate::teach::find(&self.app, &input);
        let local = step.is_some() || asked.is_some() || flow.is_some();
        if !local && !crate::configured(&self.app) {
            ui(&self.app, "draft", json!(input));
            crate::open_setup(&self.app, Some("ai"));
            return;
        }
        self.cancel();
        crate::watch_escape(&self.app, true);
        let token = self.current();
        self.busy.store(true, Ordering::SeqCst);
        ui(&self.app, "busy", json!(true));
        let result = async {
            crate::release(&self.app).await;
            if token != self.current() {
                return Ok(());
            }
            // Undo is about the last request, so it needs what that one left.
            if asked == Some(Ask::Undo) {
                return self.undo_last().await;
            }
            *self.job.lock().unwrap() = Job {
                // The name of a saved task isn't an order to send something.
                told: match flow {
                    Some(_) => Default::default(),
                    None => flash_core::told::Told::new(&input),
                },
                target: platform::front_app().filter(|_| !crate::in_front()),
                started: Some(Instant::now()),
                task: flash_core::history::Task {
                    at: now(),
                    request: input.clone(),
                    ..Default::default()
                },
                apps: flash_core::names::mentioned(&input, &installed),
                ..Default::default()
            };
            // Browsers need a moment before they describe a page.
            if let (Some(pid), None) = (self.pid(), &step) {
                tauri::async_runtime::spawn_blocking(move || platform::ax::wake(pid));
            }
            if let Some(flow) = flow {
                return self.repeat(flow, token).await;
            }
            match asked {
                Some(Ask::Watch(until)) => {
                    let told = self.watch(until)?;
                    self.finish(&told, "note");
                    return Ok(());
                }
                Some(Ask::StopWatching) => {
                    let was = self.stop_waiting();
                    self.finish(
                        if was {
                            "Flash stopped waiting."
                        } else {
                            "Flash isn’t waiting for anything."
                        },
                        "note",
                    );
                    return Ok(());
                }
                _ => {}
            }
            if let Some(step) = step {
                if !["label", "open", "record"].contains(&step.action.as_str()) {
                    sleep(Duration::from_millis(35)).await;
                }
                if token != self.current() {
                    return Ok(());
                }
                let result = self.act(vec![step.clone()], true).await?;
                if token == self.current() {
                    self.locals.lock().unwrap().completed(&step);
                    self.finish(if result.is_empty() { "Done" } else { &result }, "done");
                }
                Ok(())
            } else {
                self.ask(&input, token).await
            }
        }
        .await;
        if let Err(message) = result {
            if token == self.current() {
                self.failed(&message);
            }
        }
    }

    /// Say what was put back, and what can't be.
    async fn undo_last(self: &Arc<Self>) -> Result<(), String> {
        let (undone, lasting) = self.undo().await;
        let told = match (undone, lasting) {
            (0, 0) => "There’s nothing to undo.",
            (0, _) => "Flash can’t undo that. Check the app, or press Command Z there.",
            (_, 0) => "Everything Flash typed or switched is back as it was.",
            _ => "Flash put back what it typed or switched. Other steps can’t be undone, so check the app.",
        };
        self.finish(told, "note");
        Ok(())
    }

    /// Whether the last request left anything that can be put back.
    pub fn can_undo(&self) -> bool {
        !self.busy.load(Ordering::SeqCst) && !self.job.lock().unwrap().undo.is_empty()
    }

    /// What pictures may show right now: everything on the screen but the apps
    /// that are kept private, or only the app the request is about.
    pub fn look(&self) -> capture::Look {
        let (one, private) = crate::with_store(&self.app, |s| {
            (
                s.flag("onlyApp").unwrap_or(false),
                crate::private_apps(s)
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect(),
            )
        });
        let only = if one {
            self.pid()
        } else {
            self.away().map(|app| app.pid)
        };
        capture::Look { only, private }
    }

    /// The app the request is about, while the person uses another one. Then
    /// Flash works in it without the real pointer, the keyboard or the screen.
    pub(crate) fn away(&self) -> Option<platform::FrontApp> {
        if !crate::with_store(&self.app, |s| s.flag("background") != Some(false)) {
            return None;
        }
        let target = self.job.lock().unwrap().target.clone()?;
        let front = platform::front_app()?;
        (front.pid != target.pid && self.busy.load(Ordering::SeqCst)).then_some(target)
    }

    /// The process to look for buttons in.
    pub(super) fn pid(&self) -> Option<i32> {
        let following = crate::with_store(&self.app, |s| s.flag("background") == Some(false));
        let target = self.job.lock().unwrap().target.as_ref().map(|t| t.pid);
        if following {
            platform::front_app().map(|f| f.pid)
        } else {
            target.or_else(|| platform::front_app().map(|f| f.pid))
        }
    }

    /// Flash just used an app. If another one comes to the front now and nobody
    /// touched anything, it was Flash's doing.
    pub(super) fn sent(&self) {
        let mut job = self.job.lock().unwrap();
        job.hands = Some((platform::presses(), Instant::now()));
    }

    /// Another app came to the front while Flash works. A link that opened the
    /// browser takes the request along. A person who went elsewhere doesn't.
    pub fn front_changed(&self) {
        if !self.busy.load(Ordering::SeqCst) || crate::in_front() {
            return;
        }
        {
            let mut job = self.job.lock().unwrap();
            let own = job.hands.is_some_and(|(presses, at)| {
                presses == platform::presses() && at.elapsed() < Duration::from_millis(1500)
            });
            if own {
                job.target = platform::front_app();
            }
        }
        // Escape belongs to the app the person is in now. It stops Flash again
        // once they're back.
        crate::watch_escape(&self.app, self.away().is_none());
    }

    /// Wait a little while a web page loads or an app starts to describe it.
    /// Otherwise the AI looks at half a page and thinks something is missing.
    /// `site` is the address that was just opened.
    pub(super) async fn settle(&self, site: Option<&str>, token: u64) -> Result<(), String> {
        let limit = Duration::from_secs(if site.is_some() { 8 } else { 3 });
        let started = Instant::now();
        loop {
            if site.is_none() && self.job.lock().unwrap().tired {
                return Ok(());
            }
            let Some(app) = self
                .pid()
                .and_then(platform::app)
                .filter(|app| !self.look().private.contains(&app.id))
            else {
                return Ok(());
            };
            let (pid, browser) = (app.pid, flash_core::page::browser(&app.id));
            let mut web =
                act::blocking(move || platform::ax::web(pid, Duration::from_millis(200))).await?;
            web.asleep = !web.filled && (web.asleep || browser);
            if flash_core::page::ready(&web, site, started.elapsed()) {
                return Ok(());
            }
            if started.elapsed() >= limit {
                self.job.lock().unwrap().tired = true;
                return Ok(());
            }
            sleep(Duration::from_millis(150)).await;
            self.check(token)?;
        }
    }

    /// A picture for the AI, with passwords and private apps covered. Flash
    /// remembers the last one, so the person can look at exactly what was sent.
    async fn look_for(&self, service: &str) -> Result<capture::Shot, String> {
        let look = self.look();
        if let Some(app) = look
            .only
            .and_then(platform::app)
            .filter(|app| look.private.contains(&app.id))
        {
            return Err(format!(
                "Paused · You keep {} private, so Flash can’t show it to your AI.",
                app.name
            ));
        }
        let shot = take(look, true).await?;
        self.job.lock().unwrap().task.pictures += 1;
        *self.seen.lock().unwrap() = Some(Seen {
            shot: shot.clone(),
            to: service.to_string(),
            at: now(),
        });
        Ok(shot)
    }

    /// A picture that stays on this Mac, to compare with an earlier one.
    async fn compare(&self) -> Result<String, String> {
        take(self.look(), false).await.map(|shot| shot.url)
    }

    fn observe(&self, frame: &str) {
        let mut guard = self.guard.lock().unwrap();
        guard.observation = Some(frame.to_string());
        guard.fresh = true;
    }

    /// Show what Flash would do, and do nothing.
    pub(super) fn practice(&self) -> bool {
        crate::with_store(&self.app, |s| s.flag("practice").unwrap_or(false))
    }

    /// Keep the last few turns for follow-up questions.
    pub(super) fn remember(&self, text: &str, answer: &str) {
        let mut history = self.history.lock().unwrap();
        history.push(json!({ "role": "user", "content": text }));
        history.push(json!({ "role": "assistant", "content": answer }));
        let excess = history.len().saturating_sub(8);
        history.drain(..excess);
    }

    /// The AI's last words. Short ones after a task are its result.
    pub(super) fn answer(&self, words: &str) {
        let acted = self.acted.load(Ordering::SeqCst);
        let short = words.chars().count() <= 48 && !words.contains(['\n', '?']);
        self.finish(words, if acted && short { "done" } else { "reply" });
    }

    /// The request is over. Keep it for the history.
    fn close(&self, end: &str) {
        let mut job = self.job.lock().unwrap();
        let Some(started) = job.started.take() else {
            return;
        };
        job.task.end = end.to_string();
        job.task.took = started.elapsed().as_millis() as u64;
        let task = job.task.clone();
        drop(job);
        crate::keep_task(&self.app, task);
    }

    pub fn forget(&self) {
        self.history.lock().unwrap().clear();
        // A busy request still holds the conversation; it ends with the stop.
        if let Ok(mut session) = self.chatgpt.try_lock() {
            *session = None;
        }
    }
}

/// After steps that made no sense, or a target that moved, nothing was sent for
/// them. The model may look again and decide anew, a few times at most. Any
/// other problem, such as a takeover or another app in front, ends the request.
pub(super) fn replan(
    message: &str,
    refused: bool,
    replans: &mut usize,
    pixels: bool,
) -> Result<String, String> {
    if !refused && !agent::can_replan(message) {
        return Err(message.to_string());
    }
    eprintln!("flash: planning again: {message}");
    *replans += 1;
    if *replans > agent::MAX_REPLANS {
        return Err(if refused {
            "The AI’s answer didn’t make sense. Try again.".to_string()
        } else {
            STALE.to_string()
        });
    }
    Ok(if refused {
        agent::refused(message, pixels)
    } else {
        message.to_string()
    })
}

/// Screen capture blocks, so it runs off the async workers.
async fn take(look: capture::Look, sending: bool) -> Result<capture::Shot, String> {
    tauri::async_runtime::spawn_blocking(move || capture::frame(&look, sending))
        .await
        .map_err(|_| "Screen capture failed.".to_string())?
}

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn engine(app: &AppHandle) -> Arc<Engine> {
    app.state::<Arc<Engine>>().inner().clone()
}
