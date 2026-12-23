//! Repeat a task the person showed once. No AI and no pictures: every button
//! and field is found by its name, and what matters is still asked.

use super::act::blocking;
use super::*;
use crate::platform::ax;
use flash_core::flows::{Do, Flow};

const TRIES: u32 = 12;

impl Engine {
    pub(super) async fn repeat(self: &Arc<Self>, flow: Flow, token: u64) -> Result<(), String> {
        let count = flow.actions.len();
        for (i, action) in flow.actions.iter().enumerate() {
            self.reach(&action.app, &action.name, token).await?;
            match &action.what {
                Do::Click(name) => {
                    let step = Step {
                        name: Some(name.clone()),
                        ..Step::new("click")
                    };
                    self.patiently(step, i + 1 < count, token).await?;
                }
                Do::Fill { field, text } => self.fill(field, text, token).await?,
                Do::Key(key) => {
                    self.patiently(Step::with_text("press", key), i + 1 < count, token)
                        .await?;
                }
            }
            sleep(Duration::from_millis(200)).await;
            self.check(token)?;
        }
        if self.practice() {
            self.finish(PRACTICED, "reply");
        } else {
            self.finish("Done", "done");
        }
        Ok(())
    }

    /// Get the app this step was shown in.
    async fn reach(self: &Arc<Self>, id: &str, name: &str, token: u64) -> Result<(), String> {
        let here = |me: &Self| {
            let job = me.job.lock().unwrap();
            job.target.as_ref().is_some_and(|t| t.id == id)
        };
        if here(self)
            && self
                .pid()
                .is_some_and(|pid| platform::app(pid).is_some_and(|a| a.id == id))
        {
            return Ok(());
        }
        if self.practice() {
            return Ok(());
        }
        self.sent();
        match platform::running(id) {
            Some(app) => {
                platform::activate(app.pid);
            }
            None => crate::open_bundle(id).map_err(|_| format!("Could not open {name}."))?,
        }
        for _ in 0..60 {
            sleep(Duration::from_millis(50)).await;
            if token != self.current() {
                return Err("Cancelled".into());
            }
            if let Some(app) = platform::front_app().filter(|f| f.id == id) {
                self.job.lock().unwrap().target = Some(app);
                sleep(Duration::from_millis(250)).await;
                return Ok(());
            }
        }
        Err(format!("Could not open {name}."))
    }

    /// A window that's still opening doesn't have its buttons yet. Looking for
    /// a name again is safe, because nothing was sent.
    async fn patiently(self: &Arc<Self>, step: Step, more: bool, token: u64) -> Result<(), String> {
        for left in (0..TRIES).rev() {
            let frame = self.compare().await?;
            self.observe(&frame);
            match self.step(step.clone(), false, more, None).await {
                Err(m) if (m == agent::NO_NAME || m == agent::SCROLLED) && left > 0 => {
                    sleep(Duration::from_millis(250)).await;
                    if token != self.current() {
                        return Err("Cancelled".into());
                    }
                }
                Err(m) if m == agent::NO_NAME || m == agent::SCROLLED => {
                    return Err(format!(
                        "Paused · Flash can’t find “{}”. The app may look different now.",
                        step.name.as_deref().unwrap_or("")
                    ))
                }
                Err(m) if m == agent::MANY_NAMES => {
                    return Err(format!(
                        "Paused · There are several “{}”, so Flash can’t tell which one.",
                        step.name.as_deref().unwrap_or("")
                    ))
                }
                other => return other.map(|_| ()),
            }
        }
        Ok(())
    }

    async fn fill(self: &Arc<Self>, field: &str, text: &str, token: u64) -> Result<(), String> {
        let screen = capture::bounds()?.rect();
        for _ in 0..TRIES {
            let pid = self.pid().ok_or(STALE)?;
            let name = field.to_string();
            let ready = blocking(move || {
                if let Some(now) = ax::focused(pid).filter(|f| f.name == name || name.is_empty()) {
                    return Some(now);
                }
                let scan = ax::scan(pid, screen, ax::Want::Fields, Duration::from_millis(500));
                let mut same = scan.items.iter().filter(|i| i.control.name == name);
                // Two fields with one name: Flash doesn't guess.
                let (Some(only), None) = (same.next(), same.next()) else {
                    return None;
                };
                only.element.focus();
                ax::focused(pid).filter(|f| f.name == name)
            })
            .await?;
            let Some(ready) = ready else {
                sleep(Duration::from_millis(250)).await;
                self.check(token)?;
                continue;
            };
            if ready.secure {
                return Err("Paused · Type the password yourself, then run this again.".into());
            }
            let before = ready.element.text().unwrap_or_default();
            if before == text {
                return Ok(());
            }
            if !before.is_empty() {
                self.patiently(Step::with_text("press", "primary+a"), true, token)
                    .await?;
            }
            let step = Step::with_text("type", text);
            return self.patiently(step, true, token).await;
        }
        Err(format!("Paused · Flash can’t find the field “{field}”."))
    }
}
