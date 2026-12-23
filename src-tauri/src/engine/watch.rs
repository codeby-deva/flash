//! “Tell me when it’s done”: Flash reads the window it was asked in every
//! second, on this Mac and without an AI, and says when it happened. It sends
//! nothing, clicks nothing and needs no pictures.

use super::act::blocking;
use super::*;
use crate::platform::ax;
use flash_core::asks::{Look, Until, Watcher};

/// Longer than this isn't worth keeping a window open for.
const LONGEST: Duration = Duration::from_secs(2 * 60 * 60);

/// What Flash is waiting for.
pub struct Waiting {
    stop: CancellationToken,
    pub app: String,
    /// The person's own words.
    pub request: String,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Engine {
    /// Start waiting, instead of anything Flash waited for before.
    pub(super) fn watch(self: &Arc<Self>, until: Until) -> Result<String, String> {
        if !platform::trusted() {
            return Err("Allow Accessibility in Settings to control apps.".into());
        }
        let (target, request) = {
            let job = self.job.lock().unwrap();
            (job.target.clone(), job.task.request.clone())
        };
        let target = target.ok_or(STALE)?;
        if self.look().private.contains(&target.id) {
            return Err("You keep this app private, so Flash doesn’t read it.".into());
        }
        let stop = CancellationToken::new();
        *self.waiting.lock().unwrap() = Some(Waiting {
            stop: stop.clone(),
            app: target.name.clone(),
            request,
        });
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            let told = tokio::select! {
                _ = stop.cancelled() => return,
                told = me.wait_for(&target, until) => told,
            };
            me.waiting.lock().unwrap().take();
            // The bar may be hidden, and somebody may be typing: it opens
            // without the keyboard.
            crate::show(&me.app);
            me.end(
                "notice",
                json!({
                    "title": told.0,
                    "text": told.1,
                    "right": { "label": "OK", "act": "dismiss" },
                }),
            );
            crate::voice::say(&me.app, told.1);
            crate::refresh(&me.app);
        });
        Ok("I’ll tell you. You can go on with something else.".into())
    }

    async fn wait_for(
        &self,
        target: &platform::FrontApp,
        until: Until,
    ) -> (&'static str, &'static str) {
        let started = Instant::now();
        let mut watcher = Watcher::new(until);
        let pid = target.pid;
        // Windows can be anywhere, also on another screen.
        let everywhere = flash_core::controls::Rect {
            x: -50_000.0,
            y: -50_000.0,
            w: 100_000.0,
            h: 100_000.0,
        };
        loop {
            if platform::app(pid).is_none() {
                return ("Flash stopped waiting", "The app was closed.");
            }
            let scan = blocking(move || {
                ax::scan(pid, everywhere, ax::Want::Texts, Duration::from_millis(800))
            })
            .await
            .unwrap_or_default();
            match watcher.look(&scan.texts, scan.progress, scan.complete) {
                Look::Now => return ("It happened", "What you were waiting for is there."),
                Look::NoProgress => return (
                    "Nothing there shows progress",
                    "Flash can’t see when it ends. Ask “Tell me when it says” and a word instead.",
                ),
                Look::Waiting => {}
            }
            if started.elapsed() > LONGEST {
                return ("Flash stopped waiting", "It didn’t happen in two hours.");
            }
            sleep(Duration::from_millis(1000)).await;
        }
    }

    pub fn stop_waiting(&self) -> bool {
        self.waiting.lock().unwrap().take().is_some()
    }
}
