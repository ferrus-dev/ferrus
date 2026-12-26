//! A SQLite connection whose running statements can be interrupted at a deadline.
//!
//! rusqlite needs `&mut Connection` to change the progress handler, while bounded reads hold
//! `&Connection`. The handler is therefore installed once and reads the deadline from a shared
//! cell that a bounded read sets and clears.

use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::Connection;

const PROGRESS_OPS: i32 = 100;
const NO_DEADLINE: u64 = u64::MAX;

pub(crate) struct DeadlineConnection {
    connection: Connection,
    opened_at: Instant,
    /// Nanoseconds after `opened_at`, or `NO_DEADLINE`.
    deadline: Arc<AtomicU64>,
}

impl DeadlineConnection {
    pub(crate) fn new(mut connection: Connection) -> rusqlite::Result<Self> {
        let opened_at = Instant::now();
        let deadline = Arc::new(AtomicU64::new(NO_DEADLINE));
        let shared = Arc::clone(&deadline);
        connection.progress_handler(
            PROGRESS_OPS,
            Some(move || {
                let deadline = shared.load(Ordering::Relaxed);
                deadline != NO_DEADLINE && opened_at.elapsed().as_nanos() >= u128::from(deadline)
            }),
        )?;

        Ok(Self {
            connection,
            opened_at,
            deadline,
        })
    }

    pub(crate) fn interrupt_at(&self, deadline: Instant) {
        let nanos = deadline
            .saturating_duration_since(self.opened_at)
            .as_nanos();
        let nanos = u64::try_from(nanos).unwrap_or(NO_DEADLINE);
        self.deadline.store(nanos, Ordering::Relaxed);
    }

    /// Interrupts statements once `duration` has passed since `started`.
    pub(crate) fn interrupt_after(&self, started: Instant, duration: Duration) {
        match started.checked_add(duration) {
            Some(deadline) => self.interrupt_at(deadline),
            None => self.clear_deadline(),
        }
    }

    pub(crate) fn clear_deadline(&self) {
        self.deadline.store(NO_DEADLINE, Ordering::Relaxed);
    }
}

impl Deref for DeadlineConnection {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl DerefMut for DeadlineConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ErrorCode;

    const LONG_QUERY: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
                              WHERE i < 20000) SELECT count(*) FROM n";

    fn connection() -> DeadlineConnection {
        DeadlineConnection::new(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn count(connection: &Connection) -> rusqlite::Result<i64> {
        connection.query_row(LONG_QUERY, [], |row| row.get(0))
    }

    #[test]
    fn an_expired_deadline_interrupts_until_it_is_cleared() {
        let connection = connection();
        connection.interrupt_at(Instant::now());

        let error = count(&connection).unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(ErrorCode::OperationInterrupted)
        );

        connection.clear_deadline();
        assert_eq!(count(&connection).unwrap(), 20_000);
    }

    #[test]
    fn a_deadline_before_the_connection_opened_interrupts() {
        let started = Instant::now();
        let connection = connection();
        connection.interrupt_after(started, Duration::ZERO);

        assert!(count(&connection).is_err());
    }

    #[test]
    fn a_distant_or_unrepresentable_deadline_does_not_interrupt() {
        let connection = connection();
        connection.interrupt_after(Instant::now(), Duration::from_secs(3600));
        assert_eq!(count(&connection).unwrap(), 20_000);

        connection.interrupt_after(Instant::now(), Duration::MAX);
        assert_eq!(count(&connection).unwrap(), 20_000);
    }
}
