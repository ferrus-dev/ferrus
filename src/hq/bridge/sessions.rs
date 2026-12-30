//! What the sessions of Nano say while they run, beside what their journals tell.

use super::agent_manager::HeadlessHandle;
use crate::nano::wire::{Failure, ObservedEvents};
use std::collections::HashMap;
use tokio::sync::watch::Receiver;

#[derive(Default)]
pub(super) struct Sessions {
    /// A session that ended may have said something last, and its handle is gone by then.
    events: HashMap<String, Receiver<ObservedEvents>>,
    /// The last diagnostic already passed on, by run.
    notices: HashMap<String, u64>,
    /// Why the last request of a run failed. No journal has it, so it is known until the bridge ends.
    failures: HashMap<String, Failure>,
}

/// What is new in one session.
pub(super) struct News {
    pub(super) run_id: String,
    pub(super) observed: ObservedEvents,
    /// A diagnostic that was not passed on yet.
    pub(super) notice: Option<String>,
}

impl Sessions {
    pub(super) fn news<'a>(
        &mut self,
        handles: impl Iterator<Item = &'a HeadlessHandle>,
    ) -> Vec<News> {
        let mut running = Vec::new();
        for handle in handles {
            if let (Some(run_id), Some(events)) = (&handle.run_id, &handle.native_events) {
                running.push(run_id);
                self.events
                    .entry(run_id.clone())
                    .or_insert_with(|| events.clone());
            }
        }

        let mut news = Vec::new();
        for (run_id, events) in &mut self.events {
            // `Receiver::has_changed` fails for a session that ended, though its last words are unread.
            if !events.borrow().has_changed() {
                continue;
            }

            let observed = events.borrow_and_update().clone();
            let seen = self.notices.entry(run_id.clone()).or_default();
            let is_new = observed.notice_sequence > *seen;
            *seen = observed.notice_sequence;
            if let Some(failure) = &observed.failure {
                self.failures.insert(run_id.clone(), failure.clone());
            }

            news.push(News {
                run_id: run_id.clone(),
                notice: observed.notice.clone().filter(|_| is_new),
                observed,
            });
        }

        self.events
            .retain(|run_id, events| events.has_changed().is_ok() || running.contains(&run_id));
        news
    }

    pub(super) fn failure(&self, run_id: &str) -> Option<&Failure> {
        self.failures.get(run_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nano::wire::Event;
    use tokio::sync::watch;

    #[test]
    fn the_last_words_of_a_session_are_read_after_it_ended() {
        let (sender, events) = watch::channel(ObservedEvents::default());
        let mut sessions = Sessions::default();
        sessions.events.insert("run-1".into(), events);
        assert!(sessions.news(std::iter::empty()).is_empty());

        sender.send_modify(|state| {
            state.failure = Some(Failure {
                sequence: 7,
                why: "The server says: no".into(),
            });
            state.observe(Event::Error {
                code: "session_failed".into(),
            });
        });
        drop(sender);
        let news = sessions.news(std::iter::empty());
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].run_id, "run-1");
        assert_eq!(news[0].notice.as_deref(), Some("session_failed"));
        assert!(sessions.events.is_empty());
        assert_eq!(sessions.failure("run-1").unwrap().sequence, 7);
        assert!(sessions.news(std::iter::empty()).is_empty());
    }
}
