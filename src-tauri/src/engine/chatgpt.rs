//! A request on a ChatGPT plan, through Codex. Port of `Subscription` in
//! `app/codex.js`. Codex runs the conversation; Flash answers each `desktop`
//! call with the same checks as any other AI, then a new look at the screen.

use super::Engine;
use crate::codex::{self, Server};
use flash_core::{
    agent::{INSTRUCTIONS, MAX_TURNS},
    commands::{
        parse_steps, tool_description, tool_parameters, validate_with, MAX_STEPS, TOOL_NAME,
    },
};
use serde_json::{json, Value};
use std::sync::Arc;

/// One signed-in Codex with an open conversation, kept between requests.
pub struct Session {
    server: Arc<Server>,
    thread: String,
    model: String,
    preferences: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.server.close();
    }
}

fn no_result() -> Value {
    json!({ "success": false, "contentItems": [] })
}

impl Engine {
    async fn chatgpt_session(&self, model: &str, preferences: &str) -> Result<Session, String> {
        let folder = crate::connector_folder(&self.app)?;
        let server = Server::start(&folder)?;
        let version = self.app.package_info().version.to_string();
        if !server.account(&version).await? {
            return Err("Sign in with ChatGPT in Flash’s Settings.".into());
        }
        let list = server.request("model/list", json!({})).await?;
        let models = codex::models(&list["data"]);
        let chosen = models
            .iter()
            .find(|m| m["id"] == model)
            .or(models.first())
            .and_then(|m| m["id"].as_str())
            .ok_or("Select an available ChatGPT vision model in Settings.")?
            .to_string();
        let started = server
            .request(
                "thread/start",
                json!({
                    "model": chosen,
                    "modelProvider": "openai",
                    "ephemeral": true,
                    "cwd": std::env::temp_dir(),
                    "sandbox": "read-only",
                    "approvalPolicy": "never",
                    "environments": [],
                    "baseInstructions": format!(
                        "{INSTRUCTIONS} Only use the desktop function. Do not use shell, filesystem, other tools or agents."
                    ),
                    "developerInstructions": if preferences.is_empty() { Value::Null } else { json!(preferences) },
                    "dynamicTools": [{
                        "type": "function",
                        "name": TOOL_NAME,
                        "description": tool_description(false),
                        "inputSchema": tool_parameters(false),
                    }],
                }),
            )
            .await?;
        let thread = started["thread"]["id"]
            .as_str()
            .ok_or("Codex didn’t start a conversation. Try again.")?
            .to_string();
        Ok(Session {
            server,
            thread,
            model: model.to_string(),
            preferences: preferences.to_string(),
        })
    }

    /// How much of the ChatGPT plan is used, if there is a conversation to ask.
    pub async fn plan(&self) -> Result<Value, String> {
        let Ok(slot) = self.chatgpt.try_lock() else {
            return Ok(Value::Null);
        };
        let Some(session) = slot.as_ref().filter(|s| !s.server.closed()) else {
            return Ok(Value::Null);
        };
        let ask = session.server.request("account/rateLimits/read", json!({}));
        let read = tokio::time::timeout(std::time::Duration::from_secs(5), ask).await;
        let Ok(Ok(answer)) = read else {
            return Ok(Value::Null);
        };
        // Only the two numbers that matter: how full, and when it's empty again.
        let part = |name: &str| {
            let limit = &answer["rateLimits"][name];
            limit["usedPercent"]
                .as_f64()
                .map(|used| json!({ "used": used, "resets": limit["resetsAt"] }))
        };
        Ok(json!({ "now": part("primary"), "week": part("secondary") }))
    }

    pub(super) async fn ask_chatgpt(
        self: &Arc<Self>,
        text: &str,
        token: u64,
    ) -> Result<(), String> {
        let (model, preferences) = crate::with_store(&self.app, |s| {
            (
                flash_core::providers::model(&s.config, "chatgpt"),
                crate::ai_preferences(s),
            )
        });
        let mut slot = self.chatgpt.lock().await;
        if slot
            .as_ref()
            .is_some_and(|s| s.server.closed() || s.model != model || s.preferences != preferences)
        {
            *slot = None;
        }
        if slot.is_none() {
            self.status("Connecting to ChatGPT…");
            let signal = self.signal();
            let session = tokio::select! {
                _ = signal.cancelled() => return Ok(()),
                s = self.chatgpt_session(&model, &preferences) => s?,
            };
            *slot = Some(session);
        }
        if token != self.current() {
            return Ok(());
        }
        let session = slot.as_ref().unwrap();
        let result = self.chatgpt_turn(session, text, token).await;
        if result.is_err() {
            // Start clean next time rather than reuse a confused conversation.
            *slot = None;
        }
        result
    }

    async fn chatgpt_turn(
        self: &Arc<Self>,
        session: &Session,
        text: &str,
        token: u64,
    ) -> Result<(), String> {
        let server = &session.server;
        self.arm();
        self.status("Looking at your screen");
        self.settle(None, token).await?;
        let frame = self.look_for("ChatGPT").await?.url;
        if token != self.current() {
            return Ok(());
        }
        self.observe(&frame);
        let mut text = text.to_string();
        for part in self.context(super::Scale::Thousand).await {
            text.push_str("\n\n");
            text.push_str(&part);
        }
        self.status("Thinking");
        let started = server
            .request(
                "turn/start",
                json!({
                    "threadId": session.thread,
                    "input": [
                        { "type": "image", "url": frame },
                        { "type": "text", "text": text, "text_elements": [] },
                    ],
                    "effort": "low",
                }),
            )
            .await?;
        let turn = started["turn"]["id"].clone();
        let abort = || async {
            let _ = server
                .request(
                    "turn/interrupt",
                    json!({ "threadId": session.thread, "turnId": turn }),
                )
                .await;
        };
        if token != self.current() {
            abort().await;
            return Ok(());
        }
        let mut events = server.events.lock().await;
        let mut reply = String::new();
        let mut rounds = 0;
        let mut replanned = false;
        let mut replans = 0;
        let mut seen = Vec::new();
        loop {
            let signal = self.signal();
            let event = tokio::select! {
                _ = signal.cancelled() => {
                    abort().await;
                    return Ok(());
                }
                e = events.recv() => e,
            };
            let Some(event) = event else {
                return Err("Codex stopped. Try again.".into());
            };
            let p = &event.params;
            let ours = p["threadId"] == session.thread.as_str()
                && (p["turnId"] == turn || p["turn"]["id"] == turn);
            if !ours {
                if let Some(id) = event.id {
                    server
                        .send(json!({ "id": id, "result": no_result() }))
                        .await;
                }
                continue;
            }
            match event.method.as_str() {
                "item/tool/call" => {
                    let Some(id) = event.id else { continue };
                    rounds += 1;
                    if seen.contains(&id) || p["tool"] != TOOL_NAME || rounds > MAX_TURNS {
                        server
                            .send(json!({ "id": id, "result": no_result() }))
                            .await;
                        abort().await;
                        return Err("Paused. Ask to continue.".into());
                    }
                    seen.push(id.clone());
                    let steps = &p["arguments"]["steps"];
                    // Codex can go past the limit by adding a wait. Let it
                    // plan again once, before anything runs.
                    if steps.as_array().is_some_and(|s| s.len() > MAX_STEPS) && !replanned {
                        replanned = true;
                        server
                            .send(json!({ "id": id, "result": {
                                "success": false,
                                "contentItems": [{ "type": "inputText", "text": format!(
                                    "No actions ran. Send at most {MAX_STEPS} actions including waits, then inspect the screen before continuing."
                                ) }],
                            } }))
                            .await;
                        continue;
                    }
                    self.disarm();
                    let checked = parse_steps(steps).and_then(|mut steps| {
                        let apps = self.job.lock().unwrap().apps.clone();
                        validate_with(&mut steps, &apps)?;
                        Ok(steps)
                    });
                    let refused = checked.is_err();
                    let acted = match checked {
                        Ok(steps) => self.act(steps, false).await,
                        Err(e) => Err(e),
                    };
                    let acted = acted
                        .or_else(|message| super::replan(&message, refused, &mut replans, false));
                    let result = match acted {
                        Ok(result) => result,
                        Err(message) => {
                            server
                                .send(json!({ "id": id, "result": no_result() }))
                                .await;
                            abort().await;
                            return Err(message);
                        }
                    };
                    if token != self.current() {
                        server
                            .send(json!({ "id": id, "result": no_result() }))
                            .await;
                        abort().await;
                        return Ok(());
                    }
                    if self.practice() {
                        server
                            .send(json!({ "id": id, "result": no_result() }))
                            .await;
                        abort().await;
                        self.finish(super::PRACTICED, "reply");
                        return Ok(());
                    }
                    self.arm();
                    self.settle(None, token).await?;
                    let frame = self.look_for("ChatGPT").await?.url;
                    self.observe(&frame);
                    let mut told = vec![if result.is_empty() {
                        "Executed".to_string()
                    } else {
                        result
                    }];
                    told.extend(self.context(super::Scale::Thousand).await);
                    server
                        .send(json!({ "id": id, "result": {
                            "success": true,
                            "contentItems": [
                                { "type": "inputText", "text": told.join("\n\n") },
                                { "type": "inputImage", "imageUrl": frame },
                            ],
                        } }))
                        .await;
                    self.status("Checking");
                }
                "thread/tokenUsage/updated" => {
                    let last = &p["tokenUsage"]["last"];
                    self.job.lock().unwrap().task.usage.add(&json!({
                        "input_tokens": last["inputTokens"],
                        "output_tokens": last["outputTokens"],
                    }));
                }
                "item/agentMessage/delta" => {
                    if let Some(delta) = p["delta"].as_str() {
                        reply.push_str(delta);
                        self.status(&reply);
                    }
                }
                "item/completed" => {
                    if p["item"]["type"] == "agentMessage" {
                        if let Some(full) = p["item"]["text"].as_str() {
                            reply = full.to_string();
                        }
                    }
                }
                "turn/completed" => {
                    if p["turn"]["status"] != "completed" {
                        return Err(p["turn"]["error"]["message"]
                            .as_str()
                            .unwrap_or("ChatGPT request interrupted.")
                            .to_string());
                    }
                    let answer = if reply.trim().is_empty() {
                        "Done".to_string()
                    } else {
                        reply
                    };
                    self.answer(&answer);
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}
