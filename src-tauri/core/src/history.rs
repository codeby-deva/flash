//! What Flash did, for the person who asked. Kept on this computer only. It has
//! the request in their words and what each step was for, but never what was
//! typed, a picture, an address or anything else from the screen.

use crate::commands::Step;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Older ones are dropped.
pub const MOST: usize = 200;

/// How sure Flash is about a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proof {
    /// Read back from the app: the text is there, the switch is on.
    Checked,
    /// The screen changed after it.
    Changed,
    /// Sent, but nothing showed that it worked.
    Unsure,
    /// Only shown, in practice mode.
    Shown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Did {
    pub action: String,
    /// The button's or field's name, the app that was opened or the keys.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// How many characters were typed. Never which.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub typed: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
    pub proof: Proof,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A step for the history. `item` is the control's name, if Flash knows it.
pub fn did(step: &Step, item: Option<&str>, app: &str, proof: Proof) -> Did {
    let what = match step.action.as_str() {
        // The words themselves could be private, so only their number is kept.
        "press" | "open" => step.text().to_string(),
        _ => item.or(step.name.as_deref()).unwrap_or("").to_string(),
    };
    // A name can hold private text too, such as an address or a number.
    let what =
        if ["press", "open"].contains(&step.action.as_str()) || crate::controls::shareable(&what) {
            what
        } else {
            String::new()
        };
    Did {
        action: step.action.clone(),
        what,
        typed: if step.action == "type" {
            step.text().chars().count()
        } else {
            0
        },
        app: app.to_string(),
        proof,
    }
}

/// What the AI service says a request used.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub read: u64,
    pub wrote: u64,
    /// US dollars, only when the service itself says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

impl Usage {
    /// Add the numbers of one more answer, in either format.
    pub fn add(&mut self, usage: &Value) {
        let count = |names: [&str; 2]| {
            names
                .iter()
                .find_map(|n| usage[*n].as_u64())
                .unwrap_or_default()
        };
        self.read += count(["prompt_tokens", "input_tokens"]);
        self.wrote += count(["completion_tokens", "output_tokens"]);
        let cost = usage["cost"]
            .as_f64()
            .filter(|c| c.is_finite() && *c >= 0.0);
        if let Some(cost) = cost {
            self.cost = Some(self.cost.unwrap_or(0.0) + cost);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Task {
    /// When it started, in seconds since 1970. Also its name in the list.
    pub at: u64,
    pub request: String,
    /// done, answered, paused, stopped or failed.
    pub end: String,
    /// How long it took, in milliseconds.
    pub took: u64,
    /// The service that got the pictures. Empty for a built-in command.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ai: String,
    #[serde(default)]
    pub pictures: u32,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub steps: Vec<Did>,
}

/// Read the file as it is on disk. A broken one starts empty.
pub fn read(text: &str) -> Vec<Task> {
    serde_json::from_str(text).unwrap_or_default()
}

pub fn add(list: &mut Vec<Task>, task: Task) {
    list.push(task);
    let excess = list.len().saturating_sub(MOST);
    list.drain(..excess);
}

/// A task that answered or did something is worth keeping. One that never got
/// that far isn't.
pub fn worth_keeping(task: &Task) -> bool {
    !task.request.trim().is_empty() && (!task.steps.is_empty() || task.end != "stopped")
}

/// The text of “Copy a report”: what helps to find a problem, and nothing about
/// the person, their screen or what they asked for.
pub fn report(facts: &[(&str, String)], task: Option<&Task>) -> String {
    let mut out = String::from("Flash report\n");
    for (name, value) in facts {
        out.push_str(&format!("{name}: {value}\n"));
    }
    if let Some(task) = task {
        out.push_str(&format!(
            "\nLast task: {}, {} ms, {} pictures, {} tokens read, {} written\n",
            task.end, task.took, task.pictures, task.usage.read, task.usage.wrote
        ));
        for (i, step) in task.steps.iter().enumerate() {
            // Only the kind of step. Names of buttons and apps stay out.
            let proof = json!(step.proof);
            out.push_str(&format!(
                "{}. {} ({})\n",
                i + 1,
                step.action,
                proof.as_str().unwrap_or("")
            ));
        }
    }
    out.push_str("\nYour requests, names, addresses and pictures aren’t in this report.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_words_are_never_kept() {
        let d = did(
            &Step::with_text("type", "my secret"),
            Some("Message"),
            "Mail",
            Proof::Checked,
        );
        assert_eq!((d.what.as_str(), d.typed), ("Message", 9));
        assert!(!serde_json::to_string(&d).unwrap().contains("secret"));
        let d = did(
            &Step::new("click"),
            Some("ana@example.com"),
            "Mail",
            Proof::Changed,
        );
        assert_eq!(d.what, "");
        let d = did(
            &Step::with_text("press", "primary+s"),
            None,
            "Notes",
            Proof::Changed,
        );
        assert_eq!(d.what, "primary+s");
    }

    #[test]
    fn usage_adds_up_in_both_formats() {
        let mut usage = Usage::default();
        usage.add(&json!({ "prompt_tokens": 100, "completion_tokens": 5, "cost": 0.01 }));
        usage.add(&json!({ "input_tokens": 50, "output_tokens": 1 }));
        usage.add(&Value::Null);
        assert_eq!((usage.read, usage.wrote), (150, 6));
        assert_eq!(usage.cost, Some(0.01));
        let mut unknown = Usage::default();
        unknown.add(&json!({ "prompt_tokens": 1 }));
        // Never a made-up price.
        assert_eq!(unknown.cost, None);
    }

    #[test]
    fn the_list_has_an_end_and_survives_a_broken_file() {
        let mut list = read("not json");
        assert!(list.is_empty());
        for at in 0..(MOST as u64 + 5) {
            add(
                &mut list,
                Task {
                    at,
                    ..Default::default()
                },
            );
        }
        assert_eq!((list.len(), list[0].at), (MOST, 5));
        let again = read(&serde_json::to_string(&list).unwrap());
        assert_eq!(again, list);
    }

    #[test]
    fn a_report_has_nothing_private() {
        let task = Task {
            request: "write to Ana".into(),
            end: "failed".into(),
            steps: vec![Did {
                action: "click".into(),
                what: "Ana’s chat".into(),
                typed: 0,
                app: "Messages".into(),
                proof: Proof::Unsure,
            }],
            ..Default::default()
        };
        let text = report(&[("Version", "0.9.1".into())], Some(&task));
        assert!(text.contains("Version: 0.9.1") && text.contains("1. click (unsure)"));
        for private in ["Ana", "Messages", "write to"] {
            assert!(!text.contains(private), "{private}");
        }
    }

    #[test]
    fn only_real_tasks_are_kept() {
        let mut task = Task {
            request: "open notes".into(),
            end: "stopped".into(),
            ..Default::default()
        };
        assert!(!worth_keeping(&task));
        task.end = "done".into();
        assert!(worth_keeping(&task));
        task.request = " ".into();
        assert!(!worth_keeping(&task));
    }
}
