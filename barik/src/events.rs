//! Named events from `barik trigger <event>` and from the bar itself (`system_woke`).
//! Widgets subscribe while they exist; dropping the subscription unsubscribes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const SYSTEM_WOKE: &str = "system_woke";
/// The selected keyboard input source changed.
pub const INPUT_SOURCE_CHANGED: &str = "barik.input_source_changed";
/// An app was activated, launched or quit.
pub const APPS_CHANGED: &str = "barik.apps_changed";

type Handler = Arc<dyn Fn(&str) + Send + Sync>;

static HANDLERS: Mutex<Vec<(u64, Handler)>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[must_use]
pub struct Subscription(u64);

impl Drop for Subscription {
    fn drop(&mut self) {
        HANDLERS.lock().unwrap().retain(|(id, _)| *id != self.0);
    }
}

pub fn subscribe(handler: impl Fn(&str) + Send + Sync + 'static) -> Subscription {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    HANDLERS.lock().unwrap().push((id, Arc::new(handler)));
    Subscription(id)
}

pub fn publish(event: &str) {
    let handlers: Vec<Handler> = HANDLERS.lock().unwrap().iter().map(|(_, h)| h.clone()).collect();
    for h in handlers {
        h(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribers_get_events_until_dropped() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s = seen.clone();
        let sub = subscribe(move |e| s.lock().unwrap().push(e.to_owned()));
        publish("events_test_one");
        drop(sub);
        publish("events_test_two");
        let mine: Vec<String> = seen.lock().unwrap().iter().filter(|e| e.starts_with("events_test")).cloned().collect();
        assert_eq!(mine, vec!["events_test_one"]);
    }
}
