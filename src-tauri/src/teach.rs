//! “Show it once”: while the person does a task, Flash notes the names of the
//! buttons they press and what they put into fields. It starts only from
//! Settings, the bar says so the whole time, and it never reads a password.

use crate::platform::{self, ax};
use flash_core::flows::{self, Do, Flow, Recorder};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub struct Teaching {
    flows: Mutex<Vec<Flow>>,
    lesson: Mutex<Option<Arc<AtomicBool>>>,
}

fn file(app: &AppHandle) -> Option<std::path::PathBuf> {
    Some(app.path().app_config_dir().ok()?.join("workflows.json"))
}

fn teaching(app: &AppHandle) -> &Teaching {
    app.state::<Teaching>().inner()
}

pub fn load(app: &AppHandle) {
    let saved = file(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok());
    if let Some(saved) = saved {
        *teaching(app).flows.lock().unwrap() = saved;
    }
}

fn write(app: &AppHandle, flows: &[Flow]) -> Result<(), String> {
    let path = file(app).ok_or("Can't save this.")?;
    let text = serde_json::to_string_pretty(flows).map_err(|_| "Can't save this.")?;
    crate::store::write_file(&path, text.as_bytes())
}

/// For Settings: only names and how many steps, never the text in them.
pub fn list(app: &AppHandle) -> Value {
    let flows = teaching(app).flows.lock().unwrap();
    let rows = flows.iter().map(|f| {
        let mut apps: Vec<&str> = f.actions.iter().map(|a| a.name.as_str()).collect();
        apps.dedup();
        json!({ "name": f.name, "steps": f.actions.len(), "apps": apps.join(", ") })
    });
    Value::Array(rows.collect())
}

pub fn find(app: &AppHandle, request: &str) -> Option<Flow> {
    flows::find(&teaching(app).flows.lock().unwrap(), request).cloned()
}

pub fn delete(app: &AppHandle, name: &str) -> Result<(), String> {
    let mut flows = teaching(app).flows.lock().unwrap();
    let mut next = flows.clone();
    next.retain(|f| f.name != name);
    write(app, &next)?;
    *flows = next;
    Ok(())
}

pub fn active(app: &AppHandle) -> bool {
    teaching(app).lesson.lock().unwrap().is_some()
}

/// The person is finished. The recorder saves what it saw.
pub fn finish(app: &AppHandle) {
    if let Some(stop) = teaching(app).lesson.lock().unwrap().take() {
        stop.store(true, Ordering::SeqCst);
    }
}

pub fn start(app: &AppHandle, name: &str) -> Result<(), String> {
    let name = flows::valid_name(name)?;
    if !platform::trusted() {
        return Err("Allow Accessibility in Settings to control apps.".into());
    }
    finish(app);
    let stop = Arc::new(AtomicBool::new(false));
    *teaching(app).lesson.lock().unwrap() = Some(stop.clone());
    crate::ui(
        app,
        "status",
        json!("Watching. Press Stop when you’re done."),
    );
    let app = app.clone();
    std::thread::spawn(move || {
        let recorder = record(&app, &stop);
        teaching(&app).lesson.lock().unwrap().take();
        let passwords = recorder.passwords;
        let saved = recorder.finish(&name).and_then(|flow| {
            let mut flows = teaching(&app).flows.lock().unwrap();
            let mut next = flows.clone();
            flows::save(&mut next, flow)?;
            write(&app, &next)?;
            *flows = next;
            Ok(())
        });
        let (title, text) = match saved {
            Ok(()) if passwords => (
                "Flash learned it",
                "Passwords aren’t saved. Flash stops there, and you type them. Say or type its name to run it.".to_string(),
            ),
            Ok(()) => (
                "Flash learned it",
                "Say or type its name to run it.".to_string(),
            ),
            Err(problem) => ("That didn’t work", problem),
        };
        crate::ui(&app, "busy", json!(false));
        crate::engine::engine(&app).end(
            "notice",
            json!({ "title": title, "text": text, "right": { "label": "OK", "act": "dismiss" } }),
        );
        crate::refresh(&app);
    });
    Ok(())
}

/// The field being filled in, and what it said before.
struct Filling {
    app: platform::FrontApp,
    field: ax::Field,
    before: String,
    now: String,
}

impl Filling {
    fn keep(self, recorder: &mut Recorder) {
        if self.now != self.before && !self.now.is_empty() {
            recorder.add(
                &self.app.id,
                &self.app.name,
                Do::Fill {
                    field: self.field.name,
                    text: self.now,
                },
            );
        }
    }
}

fn record(app: &AppHandle, stop: &AtomicBool) -> Recorder {
    let own = std::process::id() as i32;
    let private = crate::with_store(app, crate::private_apps);
    let hidden = |app: &platform::FrontApp| private.iter().any(|(id, _)| *id == app.id);
    let mut recorder = Recorder::default();
    let mut filling: Option<Filling> = None;
    let (mut pressed, mut entered) = (platform::pressing(), false);
    let mut looked = Instant::now();
    while !stop.load(Ordering::SeqCst) && !recorder.full() {
        std::thread::sleep(Duration::from_millis(12));
        let down = platform::pressing();
        if down && !pressed {
            let place = platform::cursor().ok();
            let owner = place.and_then(ax::owner_at);
            if let (Some(place), Some(pid)) = (place, owner.filter(|pid| *pid != own)) {
                let item = ax::at(None, place);
                if let Some(done) = filling.take() {
                    done.keep(&mut recorder);
                }
                if let Some(app) = platform::app(pid).filter(|a| !hidden(a)) {
                    let name = item.map(|i| i.control.name);
                    // A click into a field is known by the text that follows.
                    if name.is_some() || ax::field_at(None, place).is_none() {
                        recorder.click(&app.id, &app.name, name.as_deref());
                    }
                }
            }
        }
        pressed = down;
        let enter = platform::enter_down();
        if enter && !entered {
            let front = platform::front_app().filter(|a| a.pid != own && !hidden(a));
            if let Some(app) = front {
                if let Some(done) = filling.take() {
                    done.keep(&mut recorder);
                }
                recorder.add(&app.id, &app.name, Do::Key("enter".into()));
            }
        }
        entered = enter;
        if looked.elapsed() > Duration::from_millis(120) {
            looked = Instant::now();
            let front = platform::front_app().filter(|a| a.pid != own && !hidden(a));
            let field = front.as_ref().and_then(|a| ax::focused(a.pid));
            match (front, field) {
                (Some(_), Some(field)) if field.secure => {
                    recorder.passwords = true;
                    if let Some(done) = filling.take() {
                        done.keep(&mut recorder);
                    }
                }
                (Some(app), Some(field)) => {
                    let text = field.element.text().unwrap_or_default();
                    match &mut filling {
                        Some(f) if f.field.element == field.element => {
                            // An app can empty a field as it sends the text.
                            if !text.is_empty() {
                                f.now = text;
                            }
                        }
                        _ => {
                            if let Some(done) = filling.take() {
                                done.keep(&mut recorder);
                            }
                            filling = Some(Filling {
                                app,
                                field,
                                before: text.clone(),
                                now: text,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(done) = filling {
        done.keep(&mut recorder);
    }
    recorder
}
