//! A test hook that takes every free frame slot.

use crate::renderer::Renderer;
use std::sync::{Arc, Mutex, PoisonError};

impl Renderer {
    /// Submits empty work into every free frame slot. The slots come free together, once a poll
    /// of the device finds all of that work done.
    pub(crate) fn fill_frame_slots(&self) {
        let admissions: Vec<_> = std::iter::from_fn(|| self.flight().try_acquire().ok()).collect();
        let count = admissions.len();
        let held = Arc::new(Mutex::new(Vec::new()));
        for admission in admissions {
            let held = Arc::clone(&held);
            self.flight().submit_with_completion(
                admission,
                self.context.submission(),
                [],
                None,
                move |complete| {
                    let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                    held.push(complete);
                    if held.len() == count {
                        held.drain(..).for_each(|complete| complete());
                    }
                },
            );
        }
    }
}
