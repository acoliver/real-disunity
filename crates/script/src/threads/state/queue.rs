use mlua::{MultiValue, Thread};

use super::{Scheduler, Waiting, id};
use crate::error::ScriptError;

impl Scheduler {
    pub(crate) fn remove(&mut self, thread: &Thread) -> Result<bool, ScriptError> {
        let taken = self.take(thread)?;
        self.origins.remove(&id(thread));
        if taken.is_some() {
            return Ok(true);
        }
        let before = self.deferred.len();
        self.deferred
            .retain(|other| id(&other.thread) != id(thread));
        Ok(before != self.deferred.len())
    }

    /// Takes a timed thread out of its queue.
    fn take(&mut self, thread: &Thread) -> Result<Option<Waiting>, ScriptError> {
        let Some(&(clock, key)) = self.keys.get(&id(thread)) else {
            return Ok(None);
        };
        let wake = key.0;
        let waiting = self
            .clocks
            .get_mut(clock)
            .and_then(|clock| clock.queue.remove(&key))
            .ok_or(ScriptError::SchedulerIndexMissing { clock, wake })?;
        self.keys.remove(&id(thread));
        Ok(Some(waiting))
    }

    /// Makes a timed thread due now. With `values` it must be in a wait and is resumed with them.
    pub(crate) fn wake(
        &mut self,
        thread: &Thread,
        values: Option<MultiValue>,
    ) -> Result<bool, ScriptError> {
        let Some(&(clock, key)) = self.keys.get(&id(thread)) else {
            return Ok(false);
        };
        let wake = key.0;
        let queued = self
            .clocks
            .get(clock)
            .and_then(|clock| clock.queue.get(&key))
            .ok_or(ScriptError::SchedulerIndexMissing { clock, wake })?;
        if values.is_some() && queued.wait.is_none() {
            return Ok(false);
        }
        let mut waiting = self
            .take(thread)?
            .ok_or(ScriptError::SchedulerIndexMissing { clock, wake })?;
        waiting.woken = true;
        if let Some(values) = values {
            waiting.args = values;
        }
        let now = self.clocks[clock].now;
        self.schedule(waiting, now);
        Ok(true)
    }

    /// Wakes a timed thread that is in the wait of kind `kind` and has not been woken yet, and
    /// resumes it with `values`. Any other thread is left as it is.
    pub(crate) fn wake_kind(
        &mut self,
        thread: &Thread,
        kind: usize,
        values: MultiValue,
    ) -> Result<bool, ScriptError> {
        let Some(&(clock, key)) = self.keys.get(&id(thread)) else {
            return Ok(false);
        };
        let wake = key.0;
        let waiting = self
            .clocks
            .get(clock)
            .and_then(|clock| clock.queue.get(&key))
            .ok_or(ScriptError::SchedulerIndexMissing { clock, wake })?;
        if waiting.wait != Some(kind) || waiting.woken {
            return Ok(false);
        }
        self.wake(thread, Some(values))
    }
}
