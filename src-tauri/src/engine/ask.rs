//! The loop with an AI service: look, think, act, look again. The first steps
//! run while the AI is still writing the rest.

use super::act::{append, Whole, BROKE_OFF};
use super::*;
use flash_core::agent::Call;
use flash_core::commands::{MAX_STEPS, TOOL_NAME};
use flash_core::providers::Format;
use flash_core::stream::{Answer, Events, Steps};
use tokio::sync::{mpsc, watch};

/// What arrives from the service.
enum News {
    /// The words so far.
    Text(String),
    /// A step that is written to its end, and the call it belongs to.
    Step(String, Value),
    /// The whole answer, or why there isn't one.
    End(Result<Value, String>),
}

/// How the steps that ran before the answer ended went.
#[derive(Default)]
struct Early {
    ran: usize,
    result: String,
    /// No further step may run.
    stop: bool,
    /// A step that couldn't be done, and whether it made no sense.
    problem: Option<(String, bool)>,
}

/// Reads an answer in the background, so it keeps arriving while Flash clicks.
fn receive(
    mut response: reqwest::Response,
    format: Format,
    label: String,
    signal: CancellationToken,
) -> (mpsc::UnboundedReceiver<News>, watch::Receiver<Option<bool>>) {
    let (send, news) = mpsc::unbounded_channel();
    let (ended, whole) = watch::channel(None);
    tauri::async_runtime::spawn(async move {
        let early = || format!("The response from {label} ended early. Check your connection.");
        let streamed = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.trim_start().starts_with("text/event-stream"));
        let read = async {
            if !streamed {
                return response.json::<Value>().await.map_err(|_| early());
            }
            let mut events = Events::default();
            let mut answer = Answer::new(format);
            let mut steps = Steps::default();
            let mut said = 0;
            loop {
                let chunk = response.chunk().await.map_err(|_| early())?;
                let last = chunk.is_none();
                let data = match chunk {
                    Some(bytes) => events.push(&bytes)?,
                    None => events.finish()?,
                };
                for data in data {
                    answer.event(&data)?;
                    if let Some((id, name, arguments)) = answer.call() {
                        if name == TOOL_NAME {
                            for step in steps.more(arguments) {
                                let _ = send.send(News::Step(id.to_string(), step));
                            }
                        }
                    } else if answer.text().len() > said {
                        said = answer.text().len();
                        let _ = send.send(News::Text(answer.text().to_string()));
                    }
                }
                if last {
                    return answer.whole().map_err(|_| early());
                }
            }
        };
        let result = tokio::select! {
            _ = signal.cancelled() => return,
            r = read => r,
        };
        // Steps that wait for the end of the answer go on, or don't.
        let _ = ended.send(Some(result.is_ok()));
        let _ = send.send(News::End(result));
    });
    (news, whole)
}

impl Engine {
    /// The model loop. At most 20 turns.
    pub(super) async fn ask(self: &Arc<Self>, text: &str, token: u64) -> Result<(), String> {
        let (id, model, preferences) = crate::with_store(&self.app, |s| {
            let id = crate::provider_id(s);
            let model = providers::model(&s.config, &id);
            (id, model, crate::ai_preferences(s))
        });
        if id == flash_core::connection::CHATGPT {
            self.job.lock().unwrap().task.ai = "ChatGPT".into();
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
        let service = crate::service_name(&self.app, &id, label);
        self.job.lock().unwrap().task.ai.clone_from(&service);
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
        let apps = self.job.lock().unwrap().apps.clone();
        let mut replans = 0;
        for i in 0..MAX_TURNS {
            self.arm();
            if !talking {
                self.status("Looking at your screen");
                self.settle(None, token).await?;
                let looking = Instant::now();
                let shot = self.look_for(&service).await?;
                eprintln!("flash: screen in {} ms", looking.elapsed().as_millis());
                if token != self.current() {
                    return Ok(());
                }
                self.observe(&shot.url);
                let mut hint = Vec::new();
                if pixels {
                    let (width, height) = flash_core::review::size(&shot.url)
                        .ok_or("Flash couldn’t see the screen.")?;
                    scale = picture::scale(&model, width, height);
                    if let Scale::Pixels(w, h) = scale {
                        hint.push(format!("The screenshot is {w} x {h} pixels."));
                    }
                }
                hint.extend(self.context(scale).await);
                messages.push(agent::screen_turn(
                    i == 0,
                    text,
                    Some(&hint.join("\n")),
                    &shot.url,
                ));
            }
            self.status("Thinking");
            let thinking = Instant::now();
            // Ask for quick answers that arrive bit by bit. A refused request did
            // nothing, so it can be asked more simply: 1 leaves out what speeds
            // it up, 2 sends only common fields and waits for the whole answer.
            // What helped is used from now on.
            let chat = provider.format == Format::Chat;
            let known = self.plain.lock().unwrap().get(&asked).copied();
            let mut level = known.unwrap_or(0);
            let response = loop {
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
                if simple && chat {
                    // Some services want to know the most an answer can cost.
                    body["max_tokens"] = json!(4096);
                }
                if !simple {
                    body["stream"] = json!(true);
                }
                if chat && level == 0 {
                    // The numbers behind “what this used”.
                    body["stream_options"] = json!({ "include_usage": true });
                    if extra.get("reasoning_effort").is_none() {
                        body["reasoning_effort"] = json!("low");
                    }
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
                        if level < 2 {
                            // OpenAI's own format has only two ways to ask.
                            level = if chat { level + 1 } else { 2 };
                            continue;
                        }
                        return Err(agent::refused_request(status, label, &reason));
                    }
                    return Err(agent::status_failure(status, label));
                }
                if level > 0 {
                    self.plain.lock().unwrap().insert(asked.clone(), level);
                }
                break response;
            };
            let (mut news, whole) =
                receive(response, provider.format, label.to_string(), self.signal());
            let mut early = Early::default();
            let body = loop {
                match news.recv().await {
                    // Stopped.
                    None => return Ok(()),
                    Some(_) if token != self.current() => return Ok(()),
                    Some(News::Text(words)) => {
                        if !agent::desktop_as_text(&words) && !words.starts_with(['{', '<']) {
                            ui(&self.app, "answering", json!(words));
                        }
                    }
                    Some(News::Step(call, step)) => {
                        if early.ran == 0 && !early.stop {
                            eprintln!(
                                "flash: first step after {} ms",
                                thinking.elapsed().as_millis()
                            );
                        }
                        if !talking && !seen.contains(&call) {
                            self.early(step, scale, &whole, &mut early).await?;
                        }
                    }
                    Some(News::End(Ok(body))) => break body,
                    Some(News::End(Err(message))) => {
                        // What ran stays done. Asking again would do it twice.
                        return Err(if early.ran > 0 {
                            BROKE_OFF.into()
                        } else {
                            message
                        });
                    }
                }
            };
            eprintln!(
                "flash: {label} answered in {} ms",
                thinking.elapsed().as_millis()
            );
            if token != self.current() {
                return Ok(());
            }
            self.job.lock().unwrap().task.usage.add(&body["usage"]);
            let reply = agent::parse(provider.format, &body, label)?;
            if reply.calls.is_empty() {
                let answer = reply
                    .content
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .ok_or("No answer from this model.")?;
                self.remember(text, &answer);
                let mut shown = answer.clone();
                if !talking && agent::desktop_as_text(&answer) {
                    shown.push_str("\n\nThese steps came back as text and didn’t run. Choose a model that supports native tool calls.");
                }
                self.answer(&shown);
                return Ok(());
            }
            let call = agent::accept_call(&reply, talking, &mut seen, label, scale, &apps)?;
            let acting = Instant::now();
            let (call_id, done) = (call.id.clone(), agent::ends(&call, text));
            let (result, again) = self.rest(call, early, &mut replans, pixels).await?;
            eprintln!("flash: acted in {} ms", acting.elapsed().as_millis());
            if token != self.current() {
                return Ok(());
            }
            if self.practice() {
                self.finish(PRACTICED, "reply");
                return Ok(());
            }
            // The model said this finishes it, and the steps were predictable:
            // no need for another screenshot and another answer.
            if done && !again {
                self.remember(text, "Done.");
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

    /// Run a step while the rest of the answer is still being written. Each one
    /// is checked like a whole batch, and a bad one ends the batch there. Err is
    /// for problems that end the request.
    async fn early(
        self: &Arc<Self>,
        step: Value,
        scale: Scale,
        whole: &watch::Receiver<Option<bool>>,
        early: &mut Early,
    ) -> Result<(), String> {
        if early.stop {
            return Ok(());
        }
        let checked = if early.ran < MAX_STEPS {
            agent::steps(&json!([step]), scale, &self.job.lock().unwrap().apps)
        } else {
            Err(format!("Expected 1–{MAX_STEPS} actions"))
        };
        let mut steps = match checked {
            Ok(steps) => steps,
            Err(problem) => {
                early.stop = true;
                early.problem = Some((problem, true));
                return Ok(());
            }
        };
        let whole: Whole = Some(whole.clone());
        // Flash can't know yet whether more steps follow, so it says so.
        match self.step(steps.remove(0), false, true, whole).await {
            Ok(done) => {
                early.ran += 1;
                append(&mut early.result, &done.feedback);
                early.stop = done.stop;
                // The AI is still writing. Taking over counts meanwhile.
                self.arm();
                Ok(())
            }
            Err(message) if agent::can_replan(&message) => {
                early.stop = true;
                early.problem = Some((message, false));
                Ok(())
            }
            Err(message) => Err(message),
        }
    }

    /// The answer is complete. Run what hasn't run yet, and say how it went.
    /// The second value is true when the model has to plan again.
    async fn rest(
        self: &Arc<Self>,
        call: Call,
        early: Early,
        replans: &mut usize,
        pixels: bool,
    ) -> Result<(String, bool), String> {
        let ran = early.ran;
        let told = |message: &str, refused: bool, replans: &mut usize| {
            let mut told = replan(message, refused, replans, pixels)?;
            if refused && ran > 0 {
                told = told.replacen(
                    "Nothing was done",
                    &format!("The first {ran} steps ran, the rest did not"),
                    1,
                );
            }
            Ok::<_, String>((told, true))
        };
        if let Some((message, refused)) = &early.problem {
            return told(message, *refused, replans);
        }
        if let (Some(problem), false) = (&call.problem, early.stop) {
            return told(problem, true, replans);
        }
        let mut result = early.result;
        if !early.stop && call.steps.len() > ran {
            // Only when the answer arrived in one piece, so all of it was
            // checked before the first step.
            match self.act(call.steps[ran..].to_vec(), false).await {
                Ok(more) => append(&mut result, &more),
                Err(message) => return told(&message, false, replans),
            }
        }
        Ok((result, false))
    }

    /// What else the AI should know with a picture: the person's notes for this
    /// app and, unless they turned it off, what the app says is in its window.
    pub(super) async fn context(&self, scale: Scale) -> Vec<String> {
        let look = self.look();
        // The same app as in the picture. One that's covered there stays out.
        let target = look
            .only
            .and_then(platform::app)
            .or_else(platform::front_app)
            .filter(|app| !look.private.contains(&app.id));
        let mut parts = Vec::new();
        let apps = self.job.lock().unwrap().apps.join(", ");
        if !apps.is_empty() {
            parts.push(format!(
                "Installed apps this request names, which open can also open: {apps}"
            ));
        }
        let (note, share) = crate::with_store(&self.app, |s| {
            (
                target.as_ref().and_then(|t| crate::app_note(s, &t.id)),
                flash_core::options::shares(&s.config),
            )
        });
        if let (Some(target), Some(note)) = (&target, note) {
            parts.push(format!("The user's own notes for {}: {note}", target.name));
        }
        if let (true, Some(target), Ok(bounds)) = (share, target, capture::bounds()) {
            let pid = target.pid;
            let reading = Instant::now();
            let page = super::act::blocking(move || {
                platform::ax::page(pid, bounds.rect(), Duration::from_millis(700))
            })
            .await
            .unwrap_or_default();
            eprintln!(
                "flash: read {} controls and {} texts in {} ms",
                page.found.len(),
                page.texts.len(),
                reading.elapsed().as_millis()
            );
            let told = flash_core::page::describe(&page, |x, y| {
                let (x, y) = (
                    (x - bounds.x) * 1000.0 / bounds.width,
                    (y - bounds.y) * 1000.0 / bounds.height,
                );
                scale.from_thousandths(x, y)
            });
            if !told.is_empty() {
                parts.push(told);
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A server on this computer that answers once, in pieces with pauses.
    fn serve(kind: &'static str, pieces: Vec<String>) -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let _ = socket.read(&mut [0; 4096]);
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nConnection: close\r\n\r\n");
            socket.write_all(head.as_bytes()).unwrap();
            for piece in pieces {
                socket.write_all(piece.as_bytes()).unwrap();
                socket.flush().unwrap();
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        address
    }

    fn arguments(part: &str) -> String {
        let delta = json!({ "choices": [{ "delta": { "tool_calls": [{
            "index": 0, "id": "a", "type": "function",
            "function": { "name": TOOL_NAME, "arguments": part },
        }] } }] });
        format!("data: {delta}\n\n")
    }

    async fn open(address: &str) -> (mpsc::UnboundedReceiver<News>, watch::Receiver<Option<bool>>) {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = client.get(address).send().await.unwrap();
        receive(
            response,
            Format::Chat,
            "Test".into(),
            CancellationToken::new(),
        )
    }

    fn end() -> String {
        let end = json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] });
        format!("data: {end}\n\ndata: [DONE]\n\n")
    }

    #[test]
    fn the_first_step_arrives_before_the_answer_ends() {
        tauri::async_runtime::block_on(async {
            let address = serve(
                "text/event-stream",
                vec![
                    arguments("{\"steps\":[{\"action\":\"click\",\"name\":\"Se"),
                    arguments("nd\",\"x\":10,\"y\":20},"),
                    arguments("{\"action\":\"press\",\"text\":\"enter\"}]"),
                    arguments(",\"done\":true}"),
                    end(),
                ],
            );
            let (mut news, whole) = open(&address).await;
            let Some(News::Step(call, step)) = news.recv().await else {
                panic!("no step")
            };
            assert_eq!((call.as_str(), &step["name"]), ("a", &json!("Send")));
            // Flash can click now. What matters still waits for the end.
            assert_eq!(*whole.borrow(), None);
            assert!(matches!(news.recv().await, Some(News::Step(_, s)) if s["text"] == "enter"));
            let Some(News::End(Ok(body))) = news.recv().await else {
                panic!("no end")
            };
            assert_eq!(*whole.borrow(), Some(true));
            let reply = agent::parse(Format::Chat, &body, "Test").unwrap();
            let call = agent::accept_call(&reply, false, &mut vec![], "Test", Scale::Thousand, &[]);
            assert_eq!(call.unwrap().steps.len(), 2);
        });
    }

    #[test]
    fn a_broken_answer_never_allows_what_matters() {
        tauri::async_runtime::block_on(async {
            let address = serve(
                "text/event-stream",
                vec![arguments(
                    "{\"steps\":[{\"action\":\"press\",\"text\":\"enter\"},{\"act",
                )],
            );
            let (mut news, whole) = open(&address).await;
            assert!(matches!(news.recv().await, Some(News::Step(..))));
            assert!(matches!(news.recv().await, Some(News::End(Err(_)))));
            assert_eq!(*whole.borrow(), Some(false));
        });
    }

    #[test]
    fn a_service_that_does_not_stream_still_works() {
        tauri::async_runtime::block_on(async {
            let body = json!({ "choices": [{ "message": { "content": "Hello" } }] });
            let address = serve("application/json", vec![body.to_string()]);
            let (mut news, _) = open(&address).await;
            let Some(News::End(Ok(got))) = news.recv().await else {
                panic!("no answer")
            };
            assert_eq!(got, body);
        });
    }
}
