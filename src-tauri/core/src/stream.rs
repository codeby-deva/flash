//! An answer that is still being written. Flash can start on the first steps
//! while the AI writes the rest. A step only counts once its last character is
//! there, and the finished answer goes through `agent::parse` like any other.

use crate::providers::Format;
use serde_json::{json, Map, Value};

/// No answer Flash asks for comes near this.
const MAX: usize = 4 * 1024 * 1024;
const BROKEN: &str = "The model sent an invalid response.";

/// Server-sent events. A chunk from the network can end anywhere, also in the
/// middle of a letter.
#[derive(Default)]
pub struct Events {
    line: Vec<u8>,
    data: String,
    size: usize,
    after_cr: bool,
}

impl Events {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        self.size += bytes.len();
        if self.size > MAX {
            return Err("The model response was too large.".into());
        }
        let mut done = Vec::new();
        for &b in bytes {
            let lf_of_crlf = b == b'\n' && self.after_cr;
            self.after_cr = b == b'\r';
            if lf_of_crlf {
                continue;
            }
            if b != b'\n' && b != b'\r' {
                self.line.push(b);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = std::str::from_utf8(&line).map_err(|_| BROKEN)?;
            if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            } else if line.is_empty() && !self.data.is_empty() {
                done.push(std::mem::take(&mut self.data));
            }
        }
        Ok(done)
    }

    /// Some servers close the connection without the last empty line.
    pub fn finish(&mut self) -> Result<Vec<String>, String> {
        self.push(b"\n\n")
    }
}

/// Puts the pieces of one answer together.
pub struct Answer {
    format: Format,
    message: Map<String, Value>,
    calls: Vec<Value>,
    usage: Value,
    finish: Option<String>,
    /// The whole answer, when the service sends it again at the end.
    whole: Option<Value>,
    text: String,
    /// The one tool call, for steps that can start early.
    call: (String, String, String),
    several: bool,
}

impl Answer {
    pub fn new(format: Format) -> Self {
        Answer {
            format,
            message: Map::new(),
            calls: Vec::new(),
            usage: Value::Null,
            finish: None,
            whole: None,
            text: String::new(),
            call: Default::default(),
            several: false,
        }
    }

    pub fn event(&mut self, data: &str) -> Result<(), String> {
        if data.trim() == "[DONE]" {
            return Ok(());
        }
        let value: Value = serde_json::from_str(data).map_err(|_| BROKEN)?;
        if !value["error"].is_null() || value["type"] == "error" {
            return Err("The model stream failed.".into());
        }
        match self.format {
            Format::Chat => self.chat(&value),
            Format::Responses => self.responses(&value),
        }
    }

    fn chat(&mut self, value: &Value) -> Result<(), String> {
        if value["usage"].is_object() {
            self.usage = value["usage"].clone();
        }
        let Some(choices) = value["choices"].as_array() else {
            return Ok(());
        };
        let Some(choice) = choices.first() else {
            return Ok(()); // only usage
        };
        if choices.len() > 1 {
            return Err(BROKEN.into());
        }
        if let Some(delta) = choice["delta"].as_object() {
            for (key, part) in delta {
                match (key.as_str(), part) {
                    (_, Value::Null) | ("role" | "tool_calls", _) => {}
                    (_, Value::String(part)) => {
                        if key == "content" {
                            self.text.push_str(part);
                        }
                        let all = self.message.entry(key.clone()).or_insert(json!(""));
                        let so_far = all.as_str().unwrap_or("").to_string();
                        *all = json!(so_far + part);
                    }
                    (_, Value::Array(parts)) => {
                        let all = self.message.entry(key.clone()).or_insert(json!([]));
                        if let Some(all) = all.as_array_mut() {
                            all.extend(parts.iter().cloned());
                        }
                    }
                    (_, other) => {
                        self.message.insert(key.clone(), other.clone());
                    }
                }
            }
            for part in choice["delta"]["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
            {
                self.tool(part)?;
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish = Some(reason.to_string());
        }
        Ok(())
    }

    fn tool(&mut self, part: &Value) -> Result<(), String> {
        // A new call has a new number, or without numbers a new id.
        let last = self.calls.len().saturating_sub(1);
        let index = match part["index"].as_u64() {
            Some(i) => usize::try_from(i).unwrap_or(usize::MAX),
            None => match part["id"].as_str() {
                Some(id) if !self.calls.is_empty() && self.calls[last]["id"] != id => last + 1,
                _ => last,
            },
        };
        if index > self.calls.len() || index > 8 {
            return Err("Unsupported tool request.".into());
        }
        if index == self.calls.len() {
            self.calls.push(json!({
                "id": "", "type": "function",
                "function": { "name": "", "arguments": "" },
            }));
        }
        self.several |= self.calls.len() > 1;
        let call = &mut self.calls[index];
        if let Some(id) = part["id"].as_str().filter(|id| !id.is_empty()) {
            if call["id"] != "" && call["id"] != id {
                return Err("Unsupported tool request.".into());
            }
            call["id"] = json!(id);
        }
        for key in ["name", "arguments"] {
            if let Some(more) = part["function"][key].as_str() {
                let so_far = call["function"][key].as_str().unwrap_or("").to_string();
                // Some servers send the whole name again with every part.
                if key == "arguments" || so_far != more {
                    call["function"][key] = json!(so_far + more);
                }
            }
        }
        // Google wants its signature back in the next turn.
        if !part["extra_content"].is_null() {
            call["extra_content"] = part["extra_content"].clone();
        }
        if index == 0 {
            let read = |v: &Value| v.as_str().unwrap_or("").to_string();
            self.call = (
                read(&call["id"]),
                read(&call["function"]["name"]),
                read(&call["function"]["arguments"]),
            );
        }
        Ok(())
    }

    fn responses(&mut self, value: &Value) -> Result<(), String> {
        let read = |v: &Value| v.as_str().unwrap_or("").to_string();
        match value["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => self.text.push_str(&read(&value["delta"])),
            "response.output_item.added" if value["item"]["type"] == "function_call" => {
                self.several |= !self.call.0.is_empty();
                if !self.several {
                    self.call = (
                        read(&value["item"]["call_id"]),
                        read(&value["item"]["name"]),
                        read(&value["item"]["arguments"]),
                    );
                }
            }
            "response.function_call_arguments.delta" if !self.several => {
                self.call.2.push_str(&read(&value["delta"]));
            }
            "response.completed" => self.whole = Some(value["response"].clone()),
            "response.failed" | "response.incomplete" => {
                return Err("The model stream failed.".into())
            }
            _ => {}
        }
        Ok(())
    }

    /// The words of the answer so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The id, name and unfinished arguments of the only tool call so far.
    pub fn call(&self) -> Option<(&str, &str, &str)> {
        (!self.several && !self.call.0.is_empty()).then_some((
            &self.call.0,
            &self.call.1,
            &self.call.2,
        ))
    }

    /// The answer in the shape it has when it arrives in one piece. An answer
    /// that broke off is an error, even if what arrived looks complete.
    pub fn whole(self) -> Result<Value, String> {
        let early = || "The model response ended early.".to_string();
        if self.format == Format::Responses {
            return self.whole.ok_or_else(early);
        }
        let reason = self.finish.ok_or_else(early)?;
        if matches!(reason.as_str(), "length" | "content_filter") {
            return Err(early());
        }
        let mut message = self.message;
        message.insert("role".into(), json!("assistant"));
        message.entry("content").or_insert(Value::Null);
        if !self.calls.is_empty() {
            message.insert("tool_calls".into(), Value::Array(self.calls));
        }
        Ok(json!({
            "choices": [{ "message": message, "finish_reason": reason }],
            "usage": self.usage,
        }))
    }
}

/// Finds each finished step in `{"steps":[{…},{…` while it is still being
/// written. It reads every character once.
#[derive(Default)]
pub struct Steps {
    read: usize,
    depth: usize,
    string: bool,
    escaped: bool,
    /// The last string at the top, and whether it's the name of the list.
    word: usize,
    key: String,
    inside: bool,
    start: usize,
}

impl Steps {
    /// `all` is everything written so far. Returns the steps that ended since
    /// the last call.
    pub fn more(&mut self, all: &str) -> Vec<Value> {
        let mut done = Vec::new();
        let bytes = all.as_bytes();
        while self.read < bytes.len() {
            let i = self.read;
            let b = bytes[i];
            self.read += 1;
            if self.string {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.string = false;
                    if self.depth == 1 {
                        self.key = all[self.word..i].to_string();
                    }
                }
                continue;
            }
            match b {
                b'"' => {
                    self.string = true;
                    self.word = i + 1;
                }
                b'[' | b'{' => {
                    self.depth += 1;
                    if b == b'[' && self.depth == 2 && self.key == "steps" {
                        self.inside = true;
                    }
                    if b == b'{' && self.depth == 3 && self.inside {
                        self.start = i;
                    }
                }
                b']' | b'}' => {
                    if b == b'}' && self.depth == 3 && self.inside {
                        if let Ok(step) = serde_json::from_str(&all[self.start..=i]) {
                            done.push(step);
                        }
                    }
                    if b == b']' && self.depth == 2 {
                        self.inside = false;
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                _ => {}
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent;

    fn read(format: Format, text: &str, size: usize) -> (Vec<Value>, Result<Value, String>) {
        let mut events = Events::default();
        let mut answer = Answer::new(format);
        let mut steps = Steps::default();
        let mut early = Vec::new();
        for chunk in text.as_bytes().chunks(size) {
            for data in events.push(chunk).unwrap() {
                if let Err(e) = answer.event(&data) {
                    return (early, Err(e));
                }
                if let Some((_, _, arguments)) = answer.call() {
                    early.extend(steps.more(arguments));
                }
            }
        }
        for data in events.finish().unwrap() {
            if let Err(e) = answer.event(&data) {
                return (early, Err(e));
            }
        }
        (early, answer.whole())
    }

    fn chat(parts: &[Value]) -> String {
        parts
            .iter()
            .map(|p| format!("data: {p}\r\n\r\n"))
            .collect::<String>()
            + "data: [DONE]\n\n"
    }

    fn arguments(text: &str) -> Value {
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": text } }] } }] })
    }

    #[test]
    fn a_chat_answer_arrives_in_any_pieces() {
        let text = chat(&[
            json!({ "choices": [{ "delta": { "role": "assistant", "content": null, "tool_calls": [
                { "index": 0, "id": "c1", "type": "function", "function": { "name": "desktop", "arguments": "" },
                  "extra_content": { "google": { "thought_signature": "s" } } }] } }] }),
            arguments("{\"steps\":[{\"action\":\"type\",\"te"),
            arguments("xt\":\"a \\\"}] é\",\"effect\":\"none\"},{\"action\":"),
            arguments("\"press\",\"text\":\"enter\"}],\"done\":true}"),
            json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            json!({ "choices": [], "usage": { "prompt_tokens": 10, "completion_tokens": 2 } }),
        ]);
        for size in [1, 2, 7, 4096] {
            let (early, whole) = read(Format::Chat, &text, size);
            assert_eq!(early.len(), 2, "{size}");
            assert_eq!(early[0]["text"], "a \"}] é");
            let whole = whole.unwrap();
            assert_eq!(whole["usage"]["prompt_tokens"], 10);
            let reply = agent::parse(Format::Chat, &whole, "X").unwrap();
            assert_eq!(reply.calls[0].id, "c1");
            assert_eq!(
                reply.message["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
                "s"
            );
            // What ran early is what the finished answer says.
            let all: Value = serde_json::from_str(&reply.calls[0].arguments).unwrap();
            assert_eq!(all["steps"].as_array().unwrap(), &early);
        }
    }

    #[test]
    fn a_responses_answer_uses_the_final_copy() {
        let done = json!({ "status": "completed", "output": [{ "type": "function_call", "call_id": "c1",
            "name": "desktop", "status": "completed", "arguments": "{\"steps\":[{\"action\":\"wait\"}]}" }] });
        let text = chat(&[
            json!({ "type": "response.output_item.added", "item": { "type": "function_call", "call_id": "c1", "name": "desktop", "arguments": "" } }),
            json!({ "type": "response.function_call_arguments.delta", "delta": "{\"steps\":[{\"action\":\"wait\"}" }),
            json!({ "type": "response.function_call_arguments.delta", "delta": "]}" }),
            json!({ "type": "response.completed", "response": done }),
        ]);
        let (early, whole) = read(Format::Responses, &text, 5);
        assert_eq!(early, [json!({ "action": "wait" })]);
        assert_eq!(whole.unwrap(), done);
    }

    #[test]
    fn an_answer_that_breaks_off_is_an_error() {
        let start = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": "desktop", "arguments": "{\"steps\":[{\"action\":\"wait\"}]}" } }] } }] });
        let (early, whole) = read(Format::Chat, &chat(std::slice::from_ref(&start)), 9);
        assert_eq!(early.len(), 1);
        assert!(whole.unwrap_err().contains("ended early"));
        let cut = json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] });
        assert!(read(Format::Chat, &chat(&[start, cut]), 9).1.is_err());
        let failed = json!({ "error": { "message": "private text" } });
        let error = read(Format::Chat, &chat(&[failed]), 9).1.unwrap_err();
        assert!(!error.contains("private"));
    }

    #[test]
    fn a_second_call_stops_the_early_start() {
        let call = |i: u64, id: &str| json!({ "choices": [{ "delta": { "tool_calls": [{ "index": i, "id": id, "function": { "name": "desktop", "arguments": "{}" } }] } }] });
        let mut answer = Answer::new(Format::Chat);
        answer.event(&call(0, "a").to_string()).unwrap();
        assert!(answer.call().is_some());
        answer.event(&call(1, "b").to_string()).unwrap();
        assert!(answer.call().is_none());
        assert!(answer.event(&call(5, "c").to_string()).is_err());
    }

    #[test]
    fn only_the_list_named_steps_counts() {
        let mut steps = Steps::default();
        let text = r#"{"note":[{"action":"click"}],"steps":[{"action":"type","text":"{\"steps\":[{}]"},{"a":{"b":[{}]}}]}"#;
        let found = steps.more(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0]["action"], "type");
        assert!(steps.more(text).is_empty());
    }

    #[test]
    fn long_streams_end() {
        let mut events = Events::default();
        assert!(events.push(&vec![b'a'; MAX + 1]).is_err());
        assert!(Events::default().push(b"data: \xff\n\n").is_err());
    }
}
