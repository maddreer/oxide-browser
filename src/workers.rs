//! Un-sticks service workers that WebView2 leaves "starting" for ever.
//!
//! WebView2 has an open bug (https://github.com/MicrosoftEdge/WebView2Feedback/issues/5764): when a page's requests
//! are watched, which is how Oxide blocks ads, a service worker that uses static routes can hang while it starts
//! after a restart. Everything the page asks for then waits on it. Gmail is the well-known victim: the inbox comes
//! from its cache, but it says "Not connected" and never finishes loading. Reloading doesn't help; stopping the
//! stuck worker does, and it starts normally straight after.
//!
//! So each tab listens to DevTools' `ServiceWorker.workerVersionUpdated`, and a worker that has been installed before
//! ("activated") and is still starting after `PATIENCE` is stopped. This file is the bookkeeping; win.rs talks to
//! WebView2.

use std::{collections::HashMap, time::Duration};

use serde_json::Value;

/// A healthy worker starts in well under a second.
pub const PATIENCE: Duration = Duration::from_secs(4);
/// Stops in a row for one worker before Oxide leaves it alone (it runs again: the count starts over).
const MOST_STOPS: u32 = 3;

#[derive(Default)]
pub struct Watch {
    /// Worker version -> the number of the start it is in now.
    starting: HashMap<String, u64>,
    stops: HashMap<String, u32>,
    next: u64,
}

impl Watch {
    /// Takes the event's JSON and returns the workers that just began starting, as (version, start number).
    /// Look at each again after `PATIENCE` with `is_stuck`.
    pub fn update(&mut self, json: &str) -> Vec<(String, u64)> {
        let Ok(v) = serde_json::from_str::<Value>(json) else { return Vec::new() };
        let mut fresh = Vec::new();
        for w in v.get("versions").and_then(Value::as_array).into_iter().flatten() {
            let text = |k: &str| w.get(k).and_then(Value::as_str).unwrap_or("");
            let id = text("versionId");
            // Extensions have service workers too; those aren't affected and have their own rules.
            if id.is_empty() || !text("scriptURL").starts_with("http") {
                continue;
            }
            if text("runningStatus") == "starting" && text("status") == "activated" {
                if !self.starting.contains_key(id) {
                    self.next += 1;
                    self.starting.insert(id.to_string(), self.next);
                    fresh.push((id.to_string(), self.next));
                }
            } else {
                self.starting.remove(id);
                if text("runningStatus") == "running" {
                    self.stops.remove(id);
                }
            }
        }
        fresh
    }

    /// Is this worker still in that same start? Then it should be stopped now (and that counts as one stop).
    pub fn is_stuck(&mut self, id: &str, start: u64) -> bool {
        if self.starting.get(id) != Some(&start) {
            return false;
        }
        let n = self.stops.entry(id.to_string()).or_insert(0);
        *n += 1;
        *n <= MOST_STOPS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(running: &str, status: &str, url: &str) -> String {
        format!(r#"{{"versions":[{{"versionId":"68","registrationId":"1","scriptURL":"{url}","runningStatus":"{running}","status":"{status}"}}]}}"#)
    }
    const GMAIL: &str = "https://mail.google.com/mail/u/0/sw.js";

    #[test]
    fn stops_a_worker_that_stays_starting() {
        let mut w = Watch::default();
        let f = w.update(&ev("starting", "activated", GMAIL));
        assert_eq!(f.len(), 1);
        // Told again about the same start: nothing new.
        assert!(w.update(&ev("starting", "activated", GMAIL)).is_empty());
        assert!(w.is_stuck("68", f[0].1));
    }

    #[test]
    fn leaves_healthy_new_and_extension_workers_alone() {
        let mut w = Watch::default();
        let f = w.update(&ev("starting", "activated", GMAIL));
        w.update(&ev("running", "activated", GMAIL));
        assert!(!w.is_stuck("68", f[0].1));
        // Idle, then starting again: the old check must not stop the new start.
        w.update(&ev("stopped", "activated", GMAIL));
        assert_eq!(w.update(&ev("starting", "activated", GMAIL)).len(), 1);
        assert!(!w.is_stuck("68", f[0].1));
        let mut w = Watch::default();
        assert!(w.update(&ev("starting", "installing", GMAIL)).is_empty());
        assert!(w.update(&ev("starting", "activated", "chrome-extension://abc/bg.js")).is_empty());
        assert!(w.update("not json").is_empty());
    }

    #[test]
    fn gives_up_after_a_few_stops_until_it_runs() {
        let mut w = Watch::default();
        let mut round = |w: &mut Watch| {
            let f = w.update(&ev("starting", "activated", GMAIL));
            let stuck = w.is_stuck("68", f[0].1);
            w.update(&ev("stopped", "activated", GMAIL));
            stuck
        };
        assert_eq!([round(&mut w), round(&mut w), round(&mut w), round(&mut w)], [true, true, true, false]);
        w.update(&ev("running", "activated", GMAIL));
        w.update(&ev("stopped", "activated", GMAIL));
        assert!(round(&mut w));
    }
}
