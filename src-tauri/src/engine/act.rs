//! One step on the desktop: find what it's for, ask if it matters, do it once,
//! and check what came of it.

use super::*;
use crate::platform::ax::{self, Field, Item, Pressed};
use crate::platform::To;
use flash_core::controls::{self, Missing};
use flash_core::history::{self, Proof};
use tokio::sync::watch;

/// Whether the AI's answer has ended, and well. `None` while it's still being
/// written. Steps that matter wait for it.
pub(super) type Whole = Option<watch::Receiver<Option<bool>>>;

pub(super) const BROKE_OFF: &str =
    "Paused · The AI’s answer broke off. Some steps may be done already.";
const PRIVATE: &str = "Paused · You keep this app private, so Flash doesn’t type in it.";

/// What one step came to.
#[derive(Default)]
pub(super) struct Done {
    /// For the AI, or for the bar after a built-in command.
    pub feedback: String,
    /// The steps after it must not run.
    pub stop: bool,
}

/// What a click is for.
#[derive(Default)]
struct Aim {
    item: Option<Item>,
    /// A text field takes the keyboard instead of being pressed.
    field: Option<Field>,
}

impl Aim {
    /// The words on it, if macOS knows them.
    fn name(&self) -> Option<&str> {
        self.item
            .as_ref()
            .map(|i| i.control.name.as_str())
            .filter(|n| !n.is_empty())
    }
}

/// A way back for something Flash did.
pub enum Back {
    Text {
        field: Field,
        before: String,
        after: String,
    },
    State {
        item: Item,
        before: i64,
    },
}

/// Longer texts aren't kept for undo.
const UNDO_TEXT: usize = 100_000;

/// Accessibility talks to another app and can wait for it.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| "Something went wrong.".to_string())
}

impl Engine {
    pub async fn act(
        self: &Arc<Self>,
        mut steps: Vec<Step>,
        local_only: bool,
    ) -> Result<String, String> {
        let apps = self.job.lock().unwrap().apps.clone();
        validate_with(&mut steps, &apps)?;
        let count = steps.len();
        let mut result = String::new();
        for (index, step) in steps.into_iter().enumerate() {
            let done = self.step(step, local_only, index + 1 < count, None).await?;
            append(&mut result, &done.feedback);
            if done.stop {
                break;
            }
        }
        Ok(result)
    }

    /// Do one validated step.
    pub(super) async fn step(
        self: &Arc<Self>,
        mut s: Step,
        local_only: bool,
        more: bool,
        whole: Whole,
    ) -> Result<Done, String> {
        self.disarm();
        // A local command that would need a question goes through the checks.
        let local_only = local_only && !needs_review(&s);
        if !local_only {
            self.locals.lock().unwrap().reset();
        }
        let token = self.current();
        let bounds = capture::bounds()?;
        let a = s.action.clone();
        if !["label", "line", "box", "wait"].contains(&a.as_str()) {
            self.acted.store(true, Ordering::SeqCst);
        }
        if token != self.current() {
            return Err("Cancelled".into());
        }
        if !["label", "line", "box", "open", "record"].contains(&a.as_str()) {
            self.check(token)?;
        }
        self.status(&doing(&s));
        match a.as_str() {
            "label" | "box" | "line" => {
                crate::mark(&self.app, serde_json::to_value(&s).unwrap_or_default());
                return Ok(Done::default());
            }
            "wait" => {
                sleep(Duration::from_millis(400)).await;
                return Ok(Done::default());
            }
            "record" => return Err("Recording isn’t in the Rust build of Flash yet.".into()),
            "open" => return self.open(s, local_only, more).await,
            "copy_region" => {
                self.before(&s, &Aim::default(), None, token, whole).await?;
                let image = capture::crop(
                    s.x.unwrap_or(0.0),
                    s.y.unwrap_or(0.0),
                    s.w.unwrap_or(1000.0),
                    s.h.unwrap_or(1000.0),
                )?;
                self.check(token)?;
                crate::copy_image(&self.app, image)?;
                return Ok(Done {
                    feedback: "Screenshot copied".into(),
                    stop: false,
                });
            }
            _ => {}
        }
        if !platform::trusted() {
            return Err("Allow Accessibility in Settings to control apps.".into());
        }
        if a == "type" || a == "press" {
            return self.keys(s, local_only, more, token, whole).await;
        }
        self.pointer(&mut s, bounds, local_only, more, token, whole)
            .await
    }

    /// Open an app, a folder or a website. The request goes on in there.
    async fn open(self: &Arc<Self>, s: Step, local_only: bool, more: bool) -> Result<Done, String> {
        if self.practice() {
            self.note(&s, None, Proof::Shown);
            return Ok(Done::default());
        }
        let token = self.current();
        let away = self.away().is_some();
        let opened = crate::open_program(s.text(), away)?;
        self.sent();
        if !local_only {
            // An app that has to start needs longer than one that's there.
            for _ in 0..40 {
                sleep(Duration::from_millis(50)).await;
                let there = match &opened {
                    Some(name) => platform::named(name),
                    None => platform::browser(),
                };
                let ready = there
                    .clone()
                    .filter(|t| away || platform::front_app().is_some_and(|f| f.pid == t.pid));
                if let Some(app) = ready {
                    self.job.lock().unwrap().target = Some(app);
                    break;
                }
            }
            sleep(Duration::from_millis(120)).await;
            // The next look should show the new page, not the old or half of it.
            if opened.is_none() {
                let site = (s.text().starts_with("https://")).then(|| s.text().to_string());
                self.settle(site.as_deref(), token).await?;
            }
        }
        let done = self.after(&s, more, false, local_only).await?;
        self.note(&s, None, done.proof);
        Ok(done.into())
    }

    /// Type or press keys, in the app the request is about and nowhere else.
    async fn keys(
        self: &Arc<Self>,
        s: Step,
        local_only: bool,
        more: bool,
        token: u64,
        whole: Whole,
    ) -> Result<Done, String> {
        let away = self.away();
        let target = match &away {
            Some(app) => app.clone(),
            None => {
                // Never into Flash's own windows.
                if crate::in_front() {
                    return Err("Paused · Click the window you want to use, then try again.".into());
                }
                platform::front_app().ok_or(STALE)?
            }
        };
        if self.look().private.contains(&target.id) {
            return Err(PRIVATE.into());
        }
        let to = if away.is_some() {
            To::App(target.pid, None)
        } else {
            To::Screen
        };
        let pid = target.pid;
        let typing = s.action == "type";
        let field = if typing && !local_only {
            blocking(move || ax::focused(pid)).await?
        } else {
            None
        };
        let aim = Aim {
            item: None,
            field: field.clone(),
        };
        if !local_only {
            self.before(&s, &aim, Some(&target), token, whole).await?;
        }
        if self.practice() {
            self.note(&s, field.as_ref().map(|f| f.name.as_str()), Proof::Shown);
            return Ok(Done::default());
        }
        // Rechecked before every few letters. The person can go to another app
        // or come back at any time, but the keys keep to this one.
        let check = |me: &Arc<Self>| -> Result<(), String> {
            let fine = match to {
                To::App(..) => platform::app(pid).is_some(),
                To::Screen => platform::front_app().map(|f| f.pid) == Some(pid),
            };
            if !fine {
                return Err(STALE.into());
            }
            me.check(token)
        };
        let was = field
            .as_ref()
            .filter(|f| !f.secure)
            .and_then(|f| f.element.text())
            .filter(|t| t.len() <= UNDO_TEXT);
        check(self)?;
        if typing {
            let chars: Vec<char> = s.text().chars().collect();
            for (i, chunk) in chars.chunks(60).enumerate() {
                if i > 0 {
                    sleep(Duration::from_millis(12)).await;
                    check(self)?;
                }
                platform::type_text(&chunk.iter().collect::<String>(), to)?;
            }
            self.wrote(&target.id, s.text());
        } else {
            // Our own Escape shortcut would catch the key before the app.
            let escape = s.text() == "escape" && to == To::Screen;
            if escape {
                crate::watch_escape(&self.app, false);
            }
            let sent = platform::press(s.text(), to);
            if escape && token == self.current() && self.busy.load(Ordering::SeqCst) {
                crate::watch_escape(&self.app, true);
            }
            sent?;
        }
        self.sent();
        if !local_only {
            sleep(Duration::from_millis(if crate::slow(&self.app) {
                250
            } else {
                40
            }))
            .await;
        }
        let mut done = self.after(&s, more, false, local_only).await?;
        if let (Some(field), Some(before)) = (&field, was) {
            // Read the field back: that's proof, whatever the picture shows.
            let after = field.element.text().unwrap_or_default();
            if typing && has(&after, s.text()) && after != before {
                done.proof = Proof::Checked;
                done.feedback = "Checked: the field has that text now.".into();
                done.stop = false;
                let mut guard = self.guard.lock().unwrap();
                guard.unverified = false;
                guard.retry = None;
                drop(guard);
                self.job.lock().unwrap().undo.push(Back::Text {
                    field: field.clone(),
                    before,
                    after,
                });
            }
        }
        if done.proof != Proof::Checked && mutates(&s) {
            self.job.lock().unwrap().lasting += 1;
        }
        self.note(&s, field.as_ref().map(|f| f.name.as_str()), done.proof);
        Ok(done.into())
    }

    /// Move, click or scroll. Flash's own pointer shows where; the person's
    /// stays theirs.
    async fn pointer(
        self: &Arc<Self>,
        s: &mut Step,
        bounds: capture::Bounds,
        local_only: bool,
        more: bool,
        token: u64,
        whole: Whole,
    ) -> Result<Done, String> {
        // A model click without a position or a name means where the pointer is.
        if !local_only && s.is_click() && s.x.is_none() && s.name.is_none() {
            let at = platform::cursor()?;
            let (x, y) = thousandth(&bounds, at.x, at.y);
            if !((0.0..1000.0).contains(&x) && (0.0..1000.0).contains(&y)) {
                return Err("Pointer outside the primary display.".into());
            }
            s.x = Some(x);
            s.y = Some(y);
        }
        let aim = if s.is_click() && !local_only {
            self.aim(s, &bounds, token).await?
        } else {
            Aim::default()
        };
        let place = match (s.x, s.y) {
            (Some(x), Some(y)) => Some(platform::Point {
                x: bounds.x + (bounds.width - 1.0).min((x * bounds.width / 1000.0).round()),
                y: bounds.y + (bounds.height - 1.0).min((y * bounds.height / 1000.0).round()),
            }),
            _ => None,
        };
        // The pointer sets off while Flash checks, so checking costs no time.
        let arrives = place.map(|p| self.travel(s, p, &aim, &bounds));
        let before = if local_only {
            None
        } else {
            self.before(s, &aim, None, token, whole).await?
        };
        if let Some(arrives) = arrives {
            tokio::time::sleep_until(arrives.into()).await;
        }
        if self.practice() {
            self.tap();
            self.note(s, aim.name(), Proof::Shown);
            sleep(Duration::from_millis(350)).await;
            return Ok(Done::default());
        }
        let was = aim.item.as_ref().and_then(|i| i.element.state());
        let arrived = self
            .send(s, &aim, place, before.as_deref(), local_only, token)
            .await?;
        self.sent();
        if !local_only {
            sleep(Duration::from_millis(if crate::slow(&self.app) {
                250
            } else {
                30
            }))
            .await;
        }
        let mut done = self.after(s, more, arrived, local_only).await?;
        if let (Some(item), Some(before)) = (&aim.item, was) {
            if ["checkbox", "switch"].contains(&item.control.role)
                && item.element.state().is_some_and(|now| now != before)
            {
                done.proof = Proof::Checked;
                done.feedback = "Checked: it’s switched now.".into();
                done.stop = false;
                let mut guard = self.guard.lock().unwrap();
                guard.unverified = false;
                guard.unverified_click = false;
                guard.retry = None;
                drop(guard);
                self.job.lock().unwrap().undo.push(Back::State {
                    item: item.clone(),
                    before,
                });
            }
        }
        if s.is_click() && done.proof != Proof::Checked && aim.field.is_none() {
            self.job.lock().unwrap().lasting += 1;
        }
        self.note(s, aim.name(), done.proof);
        Ok(done.into())
    }

    /// The input itself, sent once. True when a click surely reached its place.
    async fn send(
        self: &Arc<Self>,
        s: &Step,
        aim: &Aim,
        place: Option<platform::Point>,
        before: Option<&str>,
        local_only: bool,
        token: u64,
    ) -> Result<bool, String> {
        let single = s.action == "click";
        let away = self.away();
        // By its name: macOS presses the button itself. No pointer needed, and
        // it can't hit anything else.
        if let Some(item) = aim
            .item
            .clone()
            .filter(|i| single && i.control.role != "field")
        {
            let still = item.clone();
            if !blocking(move || ax::still(&still)).await? {
                return Err(MOVED.into());
            }
            self.check(token)?;
            self.tap();
            match blocking(move || item.element.press()).await? {
                Pressed::Sent => return Ok(true),
                Pressed::Gone => return Err(MOVED.into()),
                // Nothing happened yet, so the pointer may do it.
                Pressed::No => {}
            }
        }
        let pid = match &away {
            Some(app) => Some(app.pid),
            // Another window lies over the target. A real click would hit that.
            None => match (place, self.look().only) {
                (Some(p), Some(pid)) => blocking(move || ax::owner_at(p))
                    .await?
                    .filter(|owner| *owner != pid)
                    .map(|_| pid),
                _ => None,
            },
        };
        if let Some(pid) = pid {
            if s.is_click() && !local_only {
                self.recheck(before, s).await?;
            }
            self.check(token)?;
            self.tap();
            if let Some(field) = aim.field.as_ref().filter(|_| single) {
                if field.element.focus() {
                    return Ok(true);
                }
            }
            return self.in_background(s, pid, place).map(|()| true);
        }
        self.free(token).await?;
        if s.is_click() && !local_only {
            self.recheck(before, s).await?;
        }
        let count = if s.action == "double_click" { 2 } else { 1 };
        match place {
            Some(p) if s.is_click() || s.action == "scroll" => {
                crate::click_through(&self.app, true);
                let sent = self.borrow(p, token, s).await;
                crate::click_through(&self.app, false);
                sent?;
                return Ok(true);
            }
            Some(p) => platform::move_to(p)?,
            None if s.action == "scroll" => {
                platform::scroll(s.dy.unwrap_or(0.0) as i32, None, To::Screen)?
            }
            None if s.is_click() => {
                let at = platform::cursor()?;
                platform::click(at, s.action == "right_click", count, To::Screen)?
            }
            None => {}
        }
        Ok(false)
    }

    /// Mouse input for one app's window, while the person uses another.
    fn in_background(
        &self,
        s: &Step,
        pid: i32,
        place: Option<platform::Point>,
    ) -> Result<(), String> {
        let windows = platform::windows();
        let window = windows
            .iter()
            .filter(|w| w.pid == pid)
            .find(|w| place.is_none_or(|p| w.rect.contains(p.x, p.y)))
            .ok_or(capture::GONE)?;
        let to = To::App(pid, Some(window.number));
        let (x, y) = window.rect.center();
        let place = place.unwrap_or(platform::Point { x, y });
        match s.action.as_str() {
            "scroll" => platform::scroll(s.dy.unwrap_or(0.0) as i32, Some(place), to),
            "move" => Ok(()),
            _ => platform::click(
                place,
                s.action == "right_click",
                if s.action == "double_click" { 2 } else { 1 },
                to,
            ),
        }
    }

    /// Find what a click means. A name counts more than a place: the place of a
    /// button is a guess from a picture, its name isn't.
    async fn aim(&self, s: &mut Step, bounds: &capture::Bounds, token: u64) -> Result<Aim, String> {
        let pid = self.pid();
        let screen = bounds.rect();
        let at = |s: &Step| {
            s.x.zip(s.y).map(|(x, y)| platform::Point {
                x: bounds.x + x * bounds.width / 1000.0,
                y: bounds.y + y * bounds.height / 1000.0,
            })
        };
        let mut place = at(s);
        let here = match place {
            Some(p) => blocking(move || ax::at(pid, p)).await?,
            None => None,
        };
        let mut item = here;
        // A field is found by its place. A button elsewhere can have the same
        // name, such as “Search”.
        let field = match (&item, place, s.name.clone()) {
            (None, Some(p), Some(name)) => blocking(move || ax::field_at(pid, p))
                .await?
                .filter(|f| controls::same(&name, &f.name)),
            _ => None,
        };
        if let (Some(name), None) = (s.name.clone(), &field) {
            let fits = item.as_ref().is_some_and(|i| {
                controls::find(&name, None, std::slice::from_ref(&i.control)).is_ok()
            });
            if !fits {
                let scan = match pid {
                    Some(pid) => {
                        blocking(move || {
                            ax::scan(pid, screen, ax::Want::Controls, Duration::from_millis(400))
                        })
                        .await?
                    }
                    None => Default::default(),
                };
                let list: Vec<_> = scan.items.iter().map(|i| i.control.clone()).collect();
                match controls::find(&name, place.map(|p| (p.x, p.y)), &list) {
                    Ok(i) => item = Some(scan.items[i].clone()),
                    // The picture says where it is. The name of what's really
                    // there still decides whether to ask.
                    Err(_) if place.is_some() => {}
                    Err(Missing::Many) => return Err(agent::MANY_NAMES.into()),
                    Err(Missing::None) => {
                        return Err(self.reveal(&name, screen, token).await?.into())
                    }
                }
            }
        } else if let (None, Some(p), Some(pid)) = (&item, place, pid) {
            // A place without a button. Maybe it just missed one.
            if blocking(move || ax::field_at(Some(pid), p))
                .await?
                .is_none()
            {
                let scan = blocking(move || {
                    ax::scan(pid, screen, ax::Want::Controls, Duration::from_millis(150))
                })
                .await?;
                let list: Vec<_> = scan.items.iter().map(|i| i.control.clone()).collect();
                if let Some(i) = controls::snap(p.x, p.y, &list) {
                    item = Some(scan.items[i].clone());
                }
            }
        }
        if let Some(found) = &item {
            // Click its middle, unless the place is inside already.
            let r = found.control.rect;
            if !place.is_some_and(|p| r.contains(p.x, p.y)) {
                let (x, y) = r.center();
                if !screen.contains(x, y) {
                    return Err(agent::NO_NAME.into());
                }
                let (x, y) = thousandth(bounds, x, y);
                s.x = Some(x);
                s.y = Some(y);
                place = at(s);
            }
        }
        let place = place.ok_or(agent::NO_NAME)?;
        if capture::private_at(&self.look(), place.x, place.y) {
            return Err(agent::COVERED.into());
        }
        let field = if item.is_none() {
            blocking(move || ax::field_at(pid, place)).await?
        } else {
            None
        };
        Ok(Aim { item, field })
    }

    /// Nothing visible has this name. If one control further down or up does,
    /// scroll there. The AI looks again before anything is clicked.
    async fn reveal(
        &self,
        name: &str,
        screen: controls::Rect,
        token: u64,
    ) -> Result<&'static str, String> {
        let app = self.pid().and_then(platform::app);
        let Some(app) = app.filter(|a| !self.practice() && !self.look().private.contains(&a.id))
        else {
            return Ok(agent::NO_NAME);
        };
        let items =
            blocking(move || ax::beyond(app.pid, screen, Duration::from_millis(900))).await?;
        let list: Vec<_> = items.iter().map(|i| i.control.clone()).collect();
        let item = match controls::find(name, None, &list) {
            Ok(i) => items[i].clone(),
            Err(Missing::Many) => return Ok(agent::MANY_NAMES),
            Err(Missing::None) => return Ok(agent::NO_NAME),
        };
        self.check(token)?;
        if !blocking(move || item.element.scroll_to()).await? {
            return Ok(agent::NO_NAME);
        }
        // Pages like to glide there.
        sleep(Duration::from_millis(400)).await;
        Ok(agent::SCROLLED)
    }

    /// Send Flash's pointer on its way. Says when it gets there.
    fn travel(
        &self,
        s: &Step,
        place: platform::Point,
        aim: &Aim,
        bounds: &capture::Bounds,
    ) -> Instant {
        let slow = crate::slow(&self.app);
        // The person's own window can lie over the place. An arrow on it would
        // point at the wrong app, so Flash works without one there.
        let covered = self.away().is_some_and(|app| {
            platform::windows()
                .iter()
                .find(|w| w.layer == 0 && w.rect.contains(place.x, place.y))
                .is_none_or(|w| w.pid != app.pid)
        });
        let from = {
            let mut job = self.job.lock().unwrap();
            job.unseen = covered;
            job.pointer.replace(place)
        };
        if covered {
            crate::clear_overlay(&self.app);
            return Instant::now();
        }
        let ms = flash_core::pointer::travel(
            from.map_or(f64::NAN, |f| (f.x - place.x).hypot(f.y - place.y)),
            slow,
        );
        // The outline of the button it's going for.
        let around = aim.item.as_ref().map(|i| {
            let r = i.control.rect;
            let (x, y) = thousandth(bounds, r.x, r.y);
            json!({
                "x": x, "y": y,
                "w": r.w * 1000.0 / bounds.width,
                "h": r.h * 1000.0 / bounds.height,
            })
        });
        let (x, y) = thousandth(bounds, place.x, place.y);
        crate::mark(
            &self.app,
            json!({ "action": "pointer", "x": x, "y": y, "ms": ms, "around": around, "click": s.is_click() }),
        );
        Instant::now() + Duration::from_millis(ms)
    }

    /// The pointer dips as it presses.
    fn tap(&self) {
        if !self.job.lock().unwrap().unseen {
            crate::mark(&self.app, json!({ "action": "tap" }));
        }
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
            self.tap();
            if s.action == "scroll" {
                platform::scroll(s.dy.unwrap_or(0.0) as i32, None, To::Screen)?;
            } else {
                platform::click(
                    place,
                    s.action == "right_click",
                    if s.action == "double_click" { 2 } else { 1 },
                    To::Screen,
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
    async fn before(
        self: &Arc<Self>,
        step: &Step,
        aim: &Aim,
        keys: Option<&platform::FrontApp>,
        token: u64,
        whole: Whole,
    ) -> Result<Option<String>, String> {
        let observation = {
            let mut guard = self.guard.lock().unwrap();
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
                let f = self.compare().await?;
                self.guard.lock().unwrap().observation = Some(f.clone());
                f
            }
        };
        let app = match keys {
            Some(app) => Some(app.clone()),
            None if review => self.away().or_else(platform::front_app),
            None => None,
        };
        let secure = aim.field.as_ref().is_some_and(|f| f.secure);
        let kind = if !review {
            None
        } else if step.action == "type" && secure {
            Some("secret")
        } else if step.is_click() && aim.field.is_some() && step.effect.is_none() {
            // Going into a text field costs nothing.
            None
        } else {
            cost(
                step,
                aim.name(),
                app.as_ref().map(|a| a.id.as_str()),
                cfg!(target_os = "macos"),
            )
        };
        let mode = crate::with_store(&self.app, |s| review_level(s.str("reviewMode")).to_string());
        let mut told = None;
        if review && asks(&mode, kind, false) && !self.practice() {
            // Only a finished answer may ask for something that matters.
            if let Some(mut whole) = whole {
                let ended = whole.wait_for(Option::is_some).await;
                if !ended.is_ok_and(|ok| *ok == Some(true)) {
                    return Err(BROKE_OFF.into());
                }
                self.check(token)?;
            }
            // The person already said to do this. "Every click" still asks.
            if mode == "matters" {
                told = self.job.lock().unwrap().told.covers(step, kind, aim.name());
            }
        }
        if review && told.is_none() && asks(&mode, kind, false) && !self.practice() {
            let words = self.written(app.as_ref());
            let hand = needs_hand(step, kind, aim.name().is_some());
            let question = review::question(
                &review::Proposal {
                    step,
                    item: aim.name(),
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
                crate::with_store(&self.app, crate::ui_language),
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
                let now = self.away().or_else(platform::front_app);
                if now.map(|f| f.pid) != Some(app.pid) {
                    return Err(STALE.into());
                }
            }
        }
        // The target must still look as it did in the proposal.
        let now = self.compare().await?;
        if !patch_matches(&frame, &now, step) {
            return Err(MOVED.into());
        }
        self.check(token)?;
        if let Some(order) = told {
            self.job.lock().unwrap().told.done(order);
        }
        Ok(Some(frame))
    }

    async fn recheck(&self, frame: Option<&str>, step: &Step) -> Result<(), String> {
        if let Some(frame) = frame {
            let now = self.compare().await?;
            if !patch_matches(frame, &now, step) {
                return Err(MOVED.into());
            }
        }
        Ok(())
    }

    fn wrote(&self, app: &str, text: &str) {
        let mut guard = self.guard.lock().unwrap();
        let again = guard.typed_before;
        guard.typed_before = true;
        guard.typed = (!again).then(|| (app.to_string(), text.to_string(), Instant::now()));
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
    ) -> Result<Outcome, String> {
        let nothing = Outcome {
            feedback: String::new(),
            stop: false,
            proof: Proof::Changed,
        };
        if local_only || !mutates(step) {
            return Ok(nothing);
        }
        let observation = {
            let mut guard = self.guard.lock().unwrap();
            if !["type", "scroll"].contains(&step.action.as_str()) {
                guard.typed = None;
            }
            guard.observation.clone()
        };
        let Some(observation) = observation else {
            return Ok(nothing);
        };
        let local = step.is_click() && step.x.is_some() && step.y.is_some();
        let unchanged = |frame: &str| {
            frame == observation || (local && patch_matches(&observation, frame, step))
        };
        let mut frame = self.compare().await?;
        let mut same = unchanged(&frame);
        if same {
            sleep(Duration::from_millis(110)).await;
            frame = self.compare().await?;
            same = unchanged(&frame);
        }
        // A click can fade something in. Let it finish first. Once something
        // changed and holds still, there's nothing to wait for.
        if local && (arrived || !same) {
            for i in 0..10 {
                sleep(Duration::from_millis(50)).await;
                let last = std::mem::take(&mut frame);
                frame = self.compare().await?;
                same = same && unchanged(&frame);
                let still = frame == last || patch_matches(&last, &frame, &Step::new("wait"));
                if still && (!same || i > 3) {
                    break;
                }
            }
        }
        let sent = same && local && arrived;
        let mut guard = self.guard.lock().unwrap();
        guard.unverified = same && !sent;
        guard.unverified_click = guard.unverified && local;
        guard.retry = if same { guard.attempt.clone() } else { None };
        guard.observation = Some(frame);
        guard.fresh = false;
        if sent {
            return Ok(Outcome {
                feedback: UNCERTAIN_CLICK.into(),
                stop: false,
                proof: Proof::Unsure,
            });
        }
        Ok(if guard.unverified {
            Outcome {
                feedback: format!(
                    "{}{}",
                    if local { UNCERTAIN_CLICK } else { UNCERTAIN },
                    if more {
                        " Remaining actions were skipped."
                    } else {
                        ""
                    }
                ),
                stop: true,
                proof: Proof::Unsure,
            }
        } else {
            Outcome {
                feedback: CHANGED.into(),
                ..nothing
            }
        })
    }

    /// Remember a step for the history.
    fn note(&self, s: &Step, name: Option<&str>, proof: Proof) {
        let mut job = self.job.lock().unwrap();
        let app = job.target.as_ref().map(|t| t.name.clone());
        let did = history::did(s, name, &app.unwrap_or_default(), proof);
        job.task.steps.push(did);
    }

    /// Put back what the last request typed or switched, newest first. Only
    /// where the app still shows exactly what Flash left there.
    pub async fn undo(self: &Arc<Self>) -> (usize, usize) {
        let (steps, mut lasting) = {
            let mut job = self.job.lock().unwrap();
            (
                std::mem::take(&mut job.undo),
                std::mem::take(&mut job.lasting),
            )
        };
        let mut undone = 0;
        for back in steps.into_iter().rev() {
            let done = blocking(move || match back {
                Back::Text {
                    field,
                    before,
                    after,
                } => {
                    field.element.text().as_deref() == Some(after.as_str())
                        && field.element.set_text(&before)
                        && field.element.text().as_deref() == Some(before.as_str())
                }
                Back::State { item, before } => {
                    let now = item.element.state();
                    now.is_some()
                        && now != Some(before)
                        && ax::still(&item)
                        && item.element.press() == Pressed::Sent
                }
            })
            .await
            .unwrap_or(false);
            if done {
                undone += 1;
            } else {
                lasting += 1;
            }
        }
        (undone, lasting)
    }
}

/// What came of a step, and how sure that is.
struct Outcome {
    feedback: String,
    stop: bool,
    proof: Proof,
}

impl From<Outcome> for Done {
    fn from(o: Outcome) -> Done {
        Done {
            feedback: o.feedback,
            stop: o.stop,
        }
    }
}

/// A field shows typed text with its own line breaks and spaces.
fn has(field: &str, typed: &str) -> bool {
    let plain = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let typed = plain(typed);
    !typed.is_empty() && plain(field).contains(&typed)
}

/// A place on the screen, from 0 to 1000.
fn thousandth(bounds: &capture::Bounds, x: f64, y: f64) -> (f64, f64) {
    (
        (x - bounds.x) * 1000.0 / bounds.width,
        (y - bounds.y) * 1000.0 / bounds.height,
    )
}

pub(super) fn append(result: &mut String, feedback: &str) {
    if feedback.is_empty() {
        return;
    }
    if !result.is_empty() {
        result.push(' ');
    }
    result.push_str(feedback);
}
