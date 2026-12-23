//! “Show it once”: a person does a task, Flash keeps it as named steps and can
//! repeat them later without an AI. Buttons are kept by name, never by place.
//! Text goes into named fields. Passwords are never kept.

use serde::{Deserialize, Serialize};

pub const MOST_FLOWS: usize = 50;
pub const MOST_ACTIONS: usize = 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Do {
    /// Press the button with this name.
    Click(String),
    /// Put this text into the field with this name. No name means the field
    /// the app itself has chosen.
    Fill {
        #[serde(default)]
        field: String,
        text: String,
    },
    Key(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    /// The app's bundle id and name.
    pub app: String,
    pub name: String,
    #[serde(rename = "do")]
    pub what: Do,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub name: String,
    pub actions: Vec<Action>,
}

/// The same name, however it's written or said.
fn key(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn valid_name(name: &str) -> Result<String, String> {
    let name = crate::controls::plain(name);
    if key(&name).is_empty() || name.chars().count() > 60 {
        return Err("Give it a short name, such as “Morning report”.".into());
    }
    Ok(name)
}

/// The saved task a request names: “Morning report” or “run Morning report”.
pub fn find<'a>(flows: &'a [Flow], request: &str) -> Option<&'a Flow> {
    let request = key(request);
    let short = ["run ", "do ", "repeat ", "haz ", "ejecuta ", "repite "]
        .iter()
        .find_map(|verb| request.strip_prefix(verb));
    flows.iter().find(|f| {
        let name = key(&f.name);
        name == request || Some(name.as_str()) == short
    })
}

/// Save it under its name, instead of an older one with the same name.
pub fn save(flows: &mut Vec<Flow>, flow: Flow) -> Result<(), String> {
    if flow.actions.is_empty() {
        return Err("Flash didn’t see any steps. Start again and do the task once.".into());
    }
    let name = key(&flow.name);
    flows.retain(|f| key(&f.name) != name);
    if flows.len() >= MOST_FLOWS {
        return Err("You have 50 of these. Delete one first.".into());
    }
    flows.push(flow);
    Ok(())
}

/// Collects what a person does.
#[derive(Default)]
pub struct Recorder {
    pub actions: Vec<Action>,
    /// A click that can't be found again, because macOS has no name for it.
    pub nameless: u32,
    /// A password field was used. Its text was never read.
    pub passwords: bool,
}

impl Recorder {
    pub fn full(&self) -> bool {
        self.actions.len() >= MOST_ACTIONS
    }

    pub fn add(&mut self, app: &str, name: &str, what: Do) {
        if self.full() {
            return;
        }
        // More text in the same field replaces what was there before.
        if let (Some(last), Do::Fill { field, .. }) = (self.actions.last_mut(), &what) {
            if last.app == app
                && matches!(&last.what, Do::Fill { field: before, .. } if before == field)
            {
                last.what = what;
                return;
            }
        }
        self.actions.push(Action {
            app: app.to_string(),
            name: name.to_string(),
            what,
        });
    }

    pub fn click(&mut self, app: &str, name: &str, control: Option<&str>) {
        match control
            .map(crate::controls::plain)
            .filter(|c| !c.is_empty())
        {
            Some(control) => self.add(app, name, Do::Click(control)),
            None => self.nameless += 1,
        }
    }

    /// Done, or why it can't be repeated.
    pub fn finish(self, name: &str) -> Result<Flow, String> {
        if self.nameless > 0 {
            return Err(
                "One of those buttons has no name, so Flash couldn’t find it again. Nothing was saved."
                    .into(),
            );
        }
        if self.actions.is_empty() {
            return Err("Flash didn’t see any steps. Start again and do the task once.".into());
        }
        Ok(Flow {
            name: name.to_string(),
            actions: self.actions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_kept_by_names() {
        let mut r = Recorder::default();
        r.click("com.apple.mail", "Mail", Some("New Message"));
        for text in ["A", "An", "Ana"] {
            r.add(
                "com.apple.mail",
                "Mail",
                Do::Fill {
                    field: "To:".into(),
                    text: text.into(),
                },
            );
        }
        r.add("com.apple.mail", "Mail", Do::Key("enter".into()));
        let flow = r.finish("Write to Ana").unwrap();
        assert_eq!(flow.actions.len(), 3);
        assert_eq!(
            flow.actions[1].what,
            Do::Fill {
                field: "To:".into(),
                text: "Ana".into()
            }
        );
        let text = serde_json::to_string(&flow).unwrap();
        assert_eq!(serde_json::from_str::<Flow>(&text).unwrap(), flow);
    }

    #[test]
    fn a_button_without_a_name_is_refused() {
        let mut r = Recorder::default();
        r.click("x", "X", Some("Save"));
        r.click("x", "X", Some("  "));
        assert!(r.finish("Test").is_err());
        assert!(Recorder::default().finish("Test").is_err());
    }

    #[test]
    fn found_by_its_name() {
        let flow = |name: &str| Flow {
            name: name.into(),
            actions: vec![Action {
                app: "a".into(),
                name: "A".into(),
                what: Do::Key("enter".into()),
            }],
        };
        let mut flows = vec![];
        save(&mut flows, flow("Morning report")).unwrap();
        save(&mut flows, flow("morning Report!")).unwrap();
        assert_eq!(flows.len(), 1);
        assert!(find(&flows, "Run morning report.").is_some());
        assert!(find(&flows, "haz Morning report").is_some());
        assert!(find(&flows, "write a morning report").is_none());
        assert!(save(
            &mut flows,
            Flow {
                name: "x".into(),
                actions: vec![]
            }
        )
        .is_err());
        assert!(valid_name(" … ").is_err());
        assert_eq!(valid_name(" Morning\nreport ").unwrap(), "Morning report");
    }
}
