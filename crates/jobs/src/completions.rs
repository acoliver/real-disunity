use crate::ticket::{Outcome, Ticket};
use std::collections::VecDeque;

/// Collects completed job results in submission order as they become ready.
pub struct Completions<T> {
    queue: VecDeque<Ticket<T>>,
}

/// Collects job results in submission order at a fixed update lag.
pub struct FixedCompletions<T> {
    queue: VecDeque<(usize, Ticket<T>)>,
    lag: usize,
}

impl<T> Completions<T> {
    /// Creates a sink that delivers completed results when the oldest is ready.
    pub fn when_ready() -> Self {
        Self {
            queue: VecDeque::new(),
        }
    }

    /// Creates a fixed-update sink. Submissions require an explicit update number.
    pub fn fixed(lag: usize) -> FixedCompletions<T> {
        FixedCompletions {
            queue: VecDeque::new(),
            lag,
        }
    }

    /// Adds a ticket to the end of this sink.
    pub fn push(&mut self, ticket: Ticket<T>) {
        self.queue.push_back(ticket);
    }

    /// Returns completed outcomes in submission order without waiting.
    pub fn collect(&mut self) -> Vec<Outcome<T>> {
        let mut results = Vec::new();
        while let Some(ticket) = self.queue.pop_front() {
            match ticket.try_take() {
                Ok(result) => results.push(result),
                Err(ticket) => {
                    self.queue.push_front(ticket);
                    break;
                }
            }
        }
        results
    }
}

impl<T> FixedCompletions<T> {
    /// Adds a ticket submitted at the specified update number.
    pub fn push_at(&mut self, update: usize, ticket: Ticket<T>) {
        self.queue.push_back((update, ticket));
    }

    /// Delivers due results in submission order, waiting for each due ticket.
    ///
    /// Calling this on a worker can deadlock if the job needs that worker.
    pub fn collect_at(&mut self, update: usize) -> Vec<Outcome<T>> {
        let mut results = Vec::new();
        while self
            .queue
            .front()
            .is_some_and(|(at, _)| update >= at.saturating_add(self.lag))
        {
            let Some((_, ticket)) = self.queue.pop_front() else {
                break;
            };
            results.push(ticket.wait());
        }
        results
    }
}
