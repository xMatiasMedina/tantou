//! Chat requests that are still running, so `ai_cancel` can stop them.

use crate::error::AppError;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// How long a stop for a request that hasn't started is remembered.
///
/// `ai_chat` and `ai_cancel` are separate IPC calls handled concurrently, so a
/// stop sent right after a chat can arrive before the chat has registered.
const EARLY_STOP_WINDOW: Duration = Duration::from_secs(10);

/// Running requests by the id the front end gave them.
#[derive(Debug, Default)]
pub struct Requests(Mutex<HashMap<String, Entry>>);

#[derive(Debug)]
enum Entry {
    Running(CancellationToken),
    /// Stopped before its `ai_chat` registered.
    StoppedEarly(Instant),
}

impl Requests {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Registers request `id` until the returned guard is dropped. Its token
    /// is already cancelled if the front end stopped it before it got here.
    pub fn start(&self, id: &str) -> Result<RunningRequest<'_>, AppError> {
        let mut entries = self.lock();
        forget_stale(&mut entries, Instant::now());
        let token = CancellationToken::new();
        match entries.get(id) {
            Some(Entry::Running(_)) => {
                return Err(AppError::Internal(format!(
                    "AI request \"{id}\" is already running"
                )));
            }
            Some(Entry::StoppedEarly(_)) => token.cancel(),
            None => {}
        }
        entries.insert(id.to_owned(), Entry::Running(token.clone()));
        Ok(RunningRequest {
            requests: self,
            id: id.to_owned(),
            token,
        })
    }

    /// Stops request `id`. An id that isn't running is remembered for a few
    /// seconds, in case its `ai_chat` is about to start.
    pub fn cancel(&self, id: &str) {
        let mut entries = self.lock();
        let now = Instant::now();
        forget_stale(&mut entries, now);
        match entries.get(id) {
            Some(Entry::Running(token)) => token.cancel(),
            _ => {
                entries.insert(id.to_owned(), Entry::StoppedEarly(now));
            }
        }
    }
}

fn forget_stale(entries: &mut HashMap<String, Entry>, now: Instant) {
    entries.retain(|_, entry| match entry {
        Entry::Running(_) => true,
        Entry::StoppedEarly(at) => now.duration_since(*at) < EARLY_STOP_WINDOW,
    });
}

/// A registered request; unregisters itself when dropped (finished, failed or stopped).
#[derive(Debug)]
pub struct RunningRequest<'a> {
    requests: &'a Requests,
    id: String,
    token: CancellationToken,
}

impl RunningRequest<'_> {
    /// Cancelled by `ai_cancel`.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for RunningRequest<'_> {
    fn drop(&mut self) {
        self.requests.lock().remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_should_stop_a_running_request() {
        let requests = Requests::default();
        let running = requests.start("a").expect("start");
        requests.cancel("a");
        assert!(running.token().is_cancelled());
    }

    #[test]
    fn cancel_should_leave_other_requests_running() {
        let requests = Requests::default();
        let other = requests.start("b").expect("start");
        requests.cancel("a");
        assert!(!other.token().is_cancelled());
    }

    #[test]
    fn start_should_honour_a_stop_that_arrived_first() {
        let requests = Requests::default();
        requests.cancel("a");
        let running = requests.start("a").expect("start");
        assert!(running.token().is_cancelled());
    }

    #[test]
    fn start_should_reject_an_id_that_is_already_running() {
        let requests = Requests::default();
        let _first = requests.start("a").expect("start");
        assert!(matches!(requests.start("a"), Err(AppError::Internal(_))));
    }

    #[test]
    fn a_finished_request_should_free_its_id() {
        let requests = Requests::default();
        drop(requests.start("a").expect("first"));
        let again = requests.start("a").expect("second");
        assert!(!again.token().is_cancelled());
    }

    #[test]
    fn forget_stale_should_drop_old_early_stops_only() {
        let now = Instant::now();
        let mut entries = HashMap::from([
            ("old".to_owned(), Entry::StoppedEarly(now)),
            (
                "running".to_owned(),
                Entry::Running(CancellationToken::new()),
            ),
        ]);
        forget_stale(&mut entries, now + EARLY_STOP_WINDOW);
        let left: Vec<&String> = entries.keys().collect();
        assert_eq!(left, vec!["running"]);
    }
}
