//! Running a request: built-in commands, the model loop, and every desktop
//! step with its takeover checks and approvals. Port of `run`, `execute`,
//! `finish`, `stop` and `connect` in `app/main.js`, the checks in
//! `app/controls/guard.js` and the loop in `app/chat-completions.js`.

mod chatgpt;

use crate::{capture, platform, review_window, ui};
use flash_core::picture::{self, Scale};
use flash_core::{
    agent::{self, MAX_TURNS},
    commands::{validate, Step},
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
use flash_core::agent::MOVED;
const STALE: &str = "Paused · The target changed. Ask again.";
const UNCERTAIN: &str =
    "No visible change. Inspect the next image. Do not repeat this input or assume it worked.";
const UNCERTAIN_CLICK: &str = "No visible change near the click. Inspect the new image for effects elsewhere. Do not repeat the click or assume it worked.";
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
    cached: Option<(String, Instant)>,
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
        platform::typing() || crate::bar_focused(&self.app)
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
        if step.is_none() && !crate::configured(&self.app) {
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

    /// The model loop: look, think, act, look again. At most 20 turns.
    async fn ask(self: &Arc<Self>, text: &str, token: u64) -> Result<(), String> {
        let (id, model, preferences) = crate::with_store(&self.app, |s| {
            let id = crate::provider_id(s);
            let model = providers::model(&s.config, &id);
            (id, model, crate::ai_preferences(s))
        });
        if id == flash_core::connection::CHATGPT {
            return self.ask_chatgpt(text, token).await;
        }
        let key = crate::api_key(&self.app, &id);
        let endpoint = crate::endpoint(&self.app, &id);
        let provider = match providers::find(&id) {
            Some(p) => p,
            None => {
                let name = providers::NOT_YET
                    .iter()
                    .find(|(p, _)| *p == id)
                    .map(|(_, n)| *n)
                    .unwrap_or("This connection");
                return Err(format!(
                    "{name} isn’t in the Rust build of Flash yet. Choose an API key or your own server in Settings."
                ));
            }
        };
        let label = provider.label;
        if id != "custom" && key.is_none() {
            return Err(format!("Check your {label} API key."));
        }
        let endpoint = endpoint
            .ok_or("Choose a connection in Settings and save before sharing your screen.")?;
        let history = self.history.lock().unwrap().clone();
        let dialogue = agent::conversation(text, &history, &preferences);
        let talking = dialogue.is_some();
        // The size is filled in from each picture.
        let pixels = picture::scale(&model, 1, 1).pixels();
        let mut scale = Scale::Thousand;
        let mut messages = dialogue.unwrap_or_else(|| agent::start(&history, &preferences, pixels));
        let (extra, headers) = providers::extras(&id);
        let asked = format!("{endpoint} {model}");
        let mut seen = Vec::new();
        let mut replans = 0;
        for i in 0..MAX_TURNS {
            self.arm();
            if !talking {
                self.status("Looking at your screen");
                let looking = Instant::now();
                let frame = self.frame().await?;
                eprintln!("flash: screen in {} ms", looking.elapsed().as_millis());
                if token != self.current() {
                    return Ok(());
                }
                self.observe(&frame);
                let hint = if pixels {
                    let (width, height) =
                        flash_core::review::size(&frame).ok_or("Flash couldn’t see the screen.")?;
                    scale = picture::scale(&model, width, height);
                    match scale {
                        Scale::Pixels(w, h) => Some(format!("The screenshot is {w} x {h} pixels.")),
                        Scale::Thousand => None,
                    }
                } else {
                    None
                };
                messages.push(agent::screen_turn(i == 0, text, hint.as_deref(), &frame));
            }
            self.status("Thinking");
            let thinking = Instant::now();
            // Ask for quick answers. A refused request did nothing, so it can be
            // asked more simply: 1 leaves that out, 2 sends only common fields.
            // What helped is used from now on.
            let chat = provider.format == flash_core::providers::Format::Chat;
            let known = self.plain.lock().unwrap().get(&asked).copied();
            let mut level = known.unwrap_or(0);
            let reply: Value = loop {
                let simple = level > 1;
                // Claude's thoughts are only valid in an unchanged
                // conversation, and old pictures are left out of this one.
                let plain = (chat && (simple || pixels)).then(|| agent::plain_messages(&messages));
                let mut body = agent::payload(
                    provider.format,
                    &model,
                    plain.as_deref().unwrap_or(&messages),
                    talking,
                    pixels,
                    &extra,
                );
                if simple {
                    // Some services want to know the most an answer can cost.
                    body["max_tokens"] = json!(4096);
                }
                if chat && level == 0 && extra.get("reasoning_effort").is_none() {
                    body["reasoning_effort"] = json!("low");
                }
                let mut request = self.http.post(&endpoint).json(&body);
                if let Some(key) = &key {
                    request = request.bearer_auth(key);
                }
                for (name, value) in &headers {
                    request = request.header(*name, *value);
                }
                let signal = self.signal();
                let response = tokio::select! {
                    _ = signal.cancelled() => return Ok(()),
                    r = request.send() => r,
                }
                .map_err(|e| {
                    if e.is_timeout() {
                        format!("{label} timed out. Try again.")
                    } else if e.is_connect() {
                        format!("Could not reach {label}. Check your network or proxy settings.")
                    } else {
                        format!("{label} request failed. Check your network and API key.")
                    }
                })?;
                let status = response.status().as_u16();
                if !response.status().is_success() {
                    let reason = tokio::select! {
                        _ = signal.cancelled() => return Ok(()),
                        r = response.text() => r.unwrap_or_default(),
                    };
                    let reason = agent::refusal(&reason, key.as_deref());
                    eprintln!("flash: {label} refused with {status}: {reason}");
                    if matches!(status, 400 | 422) {
                        if chat && level < 2 {
                            level += 1;
                            continue;
                        }
                        return Err(agent::refused_request(status, label, &reason));
                    }
                    return Err(agent::status_failure(status, label));
                }
                if level > 0 {
                    self.plain.lock().unwrap().insert(asked.clone(), level);
                }
                break tokio::select! {
                    _ = signal.cancelled() => return Ok(()),
                    r = response.json() => r,
                }
                .map_err(|_| {
                    format!("The response from {label} ended early. Check your connection.")
                })?;
            };
            eprintln!(
                "flash: {label} answered in {} ms",
                thinking.elapsed().as_millis()
            );
            if token != self.current() {
                return Ok(());
            }
            let reply = agent::parse(provider.format, &reply, label)?;
            if reply.calls.is_empty() {
                let answer = reply
                    .content
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .ok_or("No answer from this model.")?;
                {
                    let mut history = self.history.lock().unwrap();
                    history.push(json!({ "role": "user", "content": text }));
                    history.push(json!({ "role": "assistant", "content": answer }));
                    let excess = history.len().saturating_sub(8);
                    history.drain(..excess);
                }
                let mut shown = answer.clone();
                if !talking && agent::desktop_as_text(&answer) {
                    shown.push_str("\n\nThese steps came back as text and didn’t run. Choose a model that supports native tool calls.");
                }
                let acted = self.acted.load(Ordering::SeqCst);
                let short = shown.chars().count() <= 48 && !shown.contains(['\n', '?']);
                self.finish(&shown, if acted && short { "done" } else { "reply" });
                return Ok(());
            }
            let call = agent::accept_call(&reply, talking, &mut seen, label, scale)?;
            let call_id = call.id;
            self.disarm();
            let acting = Instant::now();
            let acted = match &call.problem {
                Some(problem) => Err(problem.clone()),
                None => self.act(call.steps, false).await,
            };
            let (result, again) = match acted {
                Ok(result) => (result, false),
                Err(message) => {
                    let told = replan(&message, call.problem.is_some(), &mut replans, pixels)?;
                    (told, true)
                }
            };
            eprintln!("flash: acted in {} ms", acting.elapsed().as_millis());
            if token != self.current() {
                return Ok(());
            }
            // The model said this finishes it, and the steps were predictable:
            // no need for another screenshot and another answer.
            if call.done && !again {
                {
                    let mut history = self.history.lock().unwrap();
                    history.push(json!({ "role": "user", "content": text }));
                    history.push(json!({ "role": "assistant", "content": "Done." }));
                    let excess = history.len().saturating_sub(8);
                    history.drain(..excess);
                }
                self.finish(if result.is_empty() { "Done" } else { &result }, "done");
                return Ok(());
            }
            if let Some(last) = messages.last_mut() {
                agent::drop_pictures(last);
            }
            messages.push(reply.message.clone());
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": if result.is_empty() { "Executed".to_string() } else { result },
            }));
        }
        Err("Paused after 20 steps.".into())
    }

    /// A new look at the screen for the model. A picture taken right after the
    /// last action is reused if it is still fresh.
    async fn frame(&self) -> Result<String, String> {
        if let Some((frame, at)) = self.guard.lock().unwrap().cached.take() {
            if at.elapsed() < Duration::from_millis(180) {
                return Ok(frame);
            }
        }
        read_screen().await
    }

    fn observe(&self, frame: &str) {
        let mut guard = self.guard.lock().unwrap();
        guard.observation = Some(frame.to_string());
        guard.fresh = true;
    }

    pub async fn act(
        self: &Arc<Self>,
        mut steps: Vec<Step>,
        local_only: bool,
    ) -> Result<String, String> {
        validate(&mut steps)?;
        // A local command that would need a question goes through the checks.
        let local_only = local_only && !steps.iter().any(needs_review);
        if !steps
            .iter()
            .all(|s| ["label", "line", "box", "wait"].contains(&s.action.as_str()))
        {
            self.acted.store(true, Ordering::SeqCst);
        }
        self.execute(steps, local_only).await
    }

    async fn execute(
        self: &Arc<Self>,
        steps: Vec<Step>,
        local_only: bool,
    ) -> Result<String, String> {
        self.disarm();
        if !local_only {
            self.locals.lock().unwrap().reset();
        }
        let token = self.current();
        let bounds = capture::bounds()?;
        let mut result = String::new();
        let count = steps.len();
        for (index, step) in steps.into_iter().enumerate() {
            let mut s = step;
            let a = s.action.clone();
            if token != self.current() {
                return Err("Cancelled".into());
            }
            let pointer_input = s.is_click() || a == "scroll";
            if !["label", "line", "box", "open", "record"].contains(&a.as_str()) {
                self.check(token)?;
            }
            self.status(&doing(&s));
            // A model click without a position means where the pointer is.
            if !local_only && s.is_click() && s.x.is_none() {
                let at = platform::cursor()?;
                let x = (at.x - bounds.x) * 1000.0 / bounds.width;
                let y = (at.y - bounds.y) * 1000.0 / bounds.height;
                if !((0.0..1000.0).contains(&x) && (0.0..1000.0).contains(&y)) {
                    return Err("Pointer outside the primary display.".into());
                }
                s.x = Some(x);
                s.y = Some(y);
            }
            // Bind each key step to one app before any question.
            let target = if a == "type" || a == "press" {
                // Never into Flash's own windows.
                if crate::in_front() {
                    return Err("Paused · Click the window you want to use, then try again.".into());
                }
                Some(platform::front_app().ok_or(STALE)?.pid)
            } else {
                None
            };
            let check_keys = |me: &Arc<Self>| -> Result<(), String> {
                if let Some(pid) = target {
                    if platform::front_app().map(|f| f.pid) != Some(pid) {
                        return Err(STALE.into());
                    }
                }
                me.check(token)
            };
            let before = if local_only {
                None
            } else {
                self.before(&s, token).await?
            };
            if token != self.current() {
                return Err("Cancelled".into());
            }
            match a.as_str() {
                "label" | "box" | "line" => {
                    crate::mark(&self.app, serde_json::to_value(&s).unwrap_or_default());
                    continue;
                }
                "copy_region" => {
                    let image = capture::crop(
                        s.x.unwrap_or(0.0),
                        s.y.unwrap_or(0.0),
                        s.w.unwrap_or(1000.0),
                        s.h.unwrap_or(1000.0),
                    )?;
                    self.check(token)?;
                    crate::copy_image(&self.app, image)?;
                    result = "Screenshot copied".into();
                    continue;
                }
                "record" => return Err("Recording isn’t in the Rust build of Flash yet.".into()),
                "open" => {
                    crate::open_program(s.text())?;
                    if !local_only {
                        sleep(Duration::from_millis(220)).await;
                    }
                    let feedback = self.after(&s, index + 1 < count, false, local_only).await?;
                    append(&mut result, &feedback);
                    if self.guard.lock().unwrap().unverified {
                        break;
                    }
                    continue;
                }
                "wait" => {
                    sleep(Duration::from_millis(400)).await;
                    continue;
                }
                _ => {}
            }
            if !platform::trusted() {
                return Err("Allow Accessibility in Settings to control apps.".into());
            }
            let place = match (s.x, s.y) {
                (Some(x), Some(y)) if a == "move" || pointer_input => Some(platform::Point {
                    x: bounds.x + (bounds.width - 1.0).min((x * bounds.width / 1000.0).round()),
                    y: bounds.y + (bounds.height - 1.0).min((y * bounds.height / 1000.0).round()),
                }),
                _ => None,
            };
            let mut arrived = false;
            if a == "move" || pointer_input {
                // Flash shows its own pointer and leaves the person's alone.
                if let Some(p) = place {
                    crate::mark(
                        &self.app,
                        json!({ "action": "pointer", "x": s.x, "y": s.y, "slow": crate::slow(&self.app) }),
                    );
                    sleep(Duration::from_millis(if crate::slow(&self.app) {
                        720
                    } else {
                        220
                    }))
                    .await;
                    let _ = p;
                }
                self.free(token).await?;
                if s.is_click() && !local_only {
                    self.recheck(before.as_deref(), &s).await?;
                }
                match place {
                    Some(p) if pointer_input => {
                        crate::click_through(&self.app, true);
                        let sent = self.borrow(p, token, &s).await;
                        crate::click_through(&self.app, false);
                        sent?;
                        arrived = true;
                    }
                    Some(p) => platform::move_to(p)?,
                    None if a == "scroll" => platform::scroll(s.dy.unwrap_or(0.0) as i32)?,
                    None if s.is_click() => {
                        let at = platform::cursor()?;
                        platform::click(
                            at,
                            a == "right_click",
                            if a == "double_click" { 2 } else { 1 },
                        )?
                    }
                    None => {}
                }
            }
            if a == "press" {
                check_keys(self)?;
                // Our own Escape shortcut would catch the key before the app.
                let escape = s.text() == "escape";
                if escape {
                    crate::watch_escape(&self.app, false);
                }
                let sent = platform::press(s.text());
                if escape && token == self.current() && self.busy.load(Ordering::SeqCst) {
                    crate::watch_escape(&self.app, true);
                }
                sent?;
            }
            if a == "type" {
                let chars: Vec<char> = s.text().chars().collect();
                for chunk in chars.chunks(60) {
                    check_keys(self)?;
                    platform::type_text(&chunk.iter().collect::<String>())?;
                    sleep(Duration::from_millis(12)).await;
                }
                self.wrote(s.text());
            }
            if !local_only {
                sleep(Duration::from_millis(if crate::slow(&self.app) {
                    250
                } else {
                    55
                }))
                .await;
            }
            let feedback = self
                .after(&s, index + 1 < count, arrived, local_only)
                .await?;
            append(&mut result, &feedback);
            if self.guard.lock().unwrap().unverified {
                break;
            }
        }
        Ok(result)
    }

    /// Never click in the middle of somebody's drag.
    async fn free(&self, token: u64) -> Result<(), String> {
        for _ in 0..100 {
            self.check(token)?;
            if !platform::pressing() {
                return Ok(());
            }
            sleep(Duration::from_millis(50)).await;
        }
        Err(PAUSED_TAKEOVER.into())
    }

    /// Borrow the real pointer for a few hundredths of a second, send the
    /// input once, and put it back where the hand would have left it.
    async fn borrow(&self, place: platform::Point, token: u64, s: &Step) -> Result<(), String> {
        let home = platform::cursor()?;
        platform::move_to(place)?;
        let sent = async {
            sleep(Duration::from_millis(15)).await;
            self.check(token)?;
            let now = platform::cursor()?;
            if now != place {
                platform::move_to(place)?;
            }
            crate::mark(&self.app, json!({ "action": "tap" }));
            if s.action == "scroll" {
                platform::scroll(s.dy.unwrap_or(0.0) as i32)?;
            } else {
                platform::click(
                    place,
                    s.action == "right_click",
                    if s.action == "double_click" { 2 } else { 1 },
                )?;
            }
            sleep(Duration::from_millis(30)).await;
            Ok::<(), String>(())
        }
        .await;
        let now = platform::cursor().unwrap_or(place);
        let (mut dx, mut dy) = (now.x - place.x, now.y - place.y);
        // No hand gets that far in this time. The position wasn't up to date.
        if dx.hypot(dy) > 200.0 {
            dx = 0.0;
            dy = 0.0;
        }
        let _ = platform::move_to(platform::Point {
            x: (home.x + dx).round(),
            y: (home.y + dy).round(),
        });
        sent
    }

    /// Checks before a step: repeated failures, approval, and that the target
    /// still looks as it did. Returns the picture the step was judged on.
    async fn before(self: &Arc<Self>, step: &Step, token: u64) -> Result<Option<String>, String> {
        let observation = {
            let mut guard = self.guard.lock().unwrap();
            guard.cached = None;
            if guard.unverified && !guard.fresh && mutates(step) {
                return Err("Paused · Waiting for a new screen.".into());
            }
            if mutates(step) {
                let attempt = signature(step);
                if guard.retry.as_deref() == Some(attempt.as_str()) {
                    return Err("Paused · That action had no visible effect.".into());
                }
                guard.attempt = Some(attempt);
            }
            guard.observation.clone()
        };
        let review = needs_review(step);
        if !step.is_click() && !review {
            return Ok(None);
        }
        self.check(token)?;
        let frame = match observation {
            Some(f) => f,
            None => {
                let f = read_screen().await?;
                self.guard.lock().unwrap().observation = Some(f.clone());
                f
            }
        };
        let app = if review { platform::front_app() } else { None };
        let kind = if review {
            cost(
                step,
                None,
                app.as_ref().map(|a| a.id.as_str()),
                cfg!(target_os = "macos"),
            )
        } else {
            None
        };
        let mode = crate::with_store(&self.app, |s| review_level(s.str("reviewMode")).to_string());
        if review && asks(&mode, kind, false) {
            let words = self.written(app.as_ref());
            let hand = needs_hand(step, kind, false);
            let question = review::question(
                &review::Proposal {
                    step,
                    item: None,
                    kind,
                    app: app.as_ref().map(|a| a.name.as_str()),
                    words: &words,
                    hand,
                },
                false,
                if cfg!(target_os = "macos") {
                    "⌘ ⇧ Return"
                } else {
                    "Ctrl + Shift + Enter"
                },
                cfg!(target_os = "macos"),
            );
            let picture = review::decode(&frame).map(|image| {
                let (patch, marker) = review::region(&image, step);
                (review::png_url(&patch), marker)
            });
            let allowed = review_window::approve(&self.app, question, picture, self.signal()).await;
            if !allowed {
                return Err("Action cancelled".into());
            }
            sleep(Duration::from_millis(85)).await;
            self.check(token)?;
            // The question was about this app. Never answer it in another one.
            if let Some(app) = &app {
                if platform::front_app().map(|f| f.pid) != Some(app.pid) {
                    return Err(STALE.into());
                }
            }
        }
        // The target must still look as it did in the proposal.
        let now = read_screen().await?;
        if !patch_matches(&frame, &now, step) {
            return Err(MOVED.into());
        }
        self.check(token)?;
        Ok(Some(frame))
    }

    async fn recheck(&self, frame: Option<&str>, step: &Step) -> Result<(), String> {
        if let Some(frame) = frame {
            let now = read_screen().await?;
            if !patch_matches(frame, &now, step) {
                return Err(MOVED.into());
            }
        }
        Ok(())
    }

    fn wrote(&self, text: &str) {
        let app = platform::front_app();
        let mut guard = self.guard.lock().unwrap();
        let again = guard.typed_before;
        guard.typed_before = true;
        guard.typed = None;
        if let (Some(app), false) = (app, again) {
            guard.typed = Some((app.id, text.to_string(), Instant::now()));
        }
    }

    fn written(&self, app: Option<&platform::FrontApp>) -> String {
        let guard = self.guard.lock().unwrap();
        match (&guard.typed, app) {
            (Some((id, text, at)), Some(app))
                if *id == app.id && at.elapsed() < Duration::from_secs(300) =>
            {
                text.clone()
            }
            _ => String::new(),
        }
    }

    /// After a step: did the screen change? Tells the model what it can't see.
    async fn after(
        &self,
        step: &Step,
        more: bool,
        arrived: bool,
        local_only: bool,
    ) -> Result<String, String> {
        if local_only || !mutates(step) {
            return Ok(String::new());
        }
        let observation = {
            let mut guard = self.guard.lock().unwrap();
            if !["type", "scroll"].contains(&step.action.as_str()) {
                guard.typed = None;
            }
            guard.observation.clone()
        };
        let Some(observation) = observation else {
            return Ok(String::new());
        };
        let local = step.is_click() && step.x.is_some() && step.y.is_some();
        let unchanged = |frame: &str| {
            frame == observation || (local && patch_matches(&observation, frame, step))
        };
        let mut frame = read_screen().await?;
        let mut same = unchanged(&frame);
        if same {
            sleep(Duration::from_millis(120)).await;
            frame = read_screen().await?;
            same = unchanged(&frame);
        }
        // A click can fade something in. Let it finish first.
        if local && (arrived || !same) {
            for i in 0..6 {
                sleep(Duration::from_millis(100)).await;
                let last = frame.clone();
                frame = read_screen().await?;
                same = same && unchanged(&frame);
                let still = frame == last || patch_matches(&last, &frame, &Step::new("wait"));
                if still && (!same || i > 1) {
                    break;
                }
            }
        }
        let sent = same && local && arrived;
        let mut guard = self.guard.lock().unwrap();
        guard.unverified = same && !sent;
        guard.unverified_click = guard.unverified && local;
        guard.retry = if same { guard.attempt.clone() } else { None };
        guard.cached = Some((frame.clone(), Instant::now()));
        guard.observation = Some(frame);
        guard.fresh = false;
        if sent {
            return Ok(UNCERTAIN_CLICK.into());
        }
        Ok(if guard.unverified {
            format!(
                "{}{}",
                if local { UNCERTAIN_CLICK } else { UNCERTAIN },
                if more {
                    " Remaining actions were skipped."
                } else {
                    ""
                }
            )
        } else {
            CHANGED.into()
        })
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
    if !refused && message != MOVED {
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
        MOVED.to_string()
    })
}

fn append(result: &mut String, feedback: &str) {
    if feedback.is_empty() {
        return;
    }
    if !result.is_empty() {
        result.push(' ');
    }
    result.push_str(feedback);
}

/// Screen capture blocks, so it runs off the async workers.
async fn read_screen() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(capture::frame)
        .await
        .map_err(|_| "Screen capture failed.".to_string())?
}

pub fn engine(app: &AppHandle) -> Arc<Engine> {
    app.state::<Arc<Engine>>().inner().clone()
}
