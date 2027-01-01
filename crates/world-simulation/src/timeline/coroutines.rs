use super::{CoroutinePhase, Task};
use crate::{LifecycleWork, ScriptMessage, TimeSpan, WaitCondition, World};

impl World {
    pub(super) fn due_coroutines(&mut self, phase: CoroutinePhase) -> Vec<Task> {
        let ids: Vec<_> = self.coroutines.entries.keys().copied().collect();
        let mut tasks = Vec::new();
        for id in ids {
            let entry = &self.coroutines.entries[&id];
            if !self.coroutine_eligible(entry.script) {
                self.coroutines.cancel(id);
                continue;
            }
            let fixed = phase == CoroutinePhase::Fixed;
            let update = phase == CoroutinePhase::Update;
            let due = match entry.wait {
                WaitCondition::FixedUpdate => fixed,
                WaitCondition::EndOfFrame => phase == CoroutinePhase::End,
                WaitCondition::NextFrame => update && entry.frame < self.clock.frame,
                WaitCondition::Scaled(_) => {
                    update
                        && self.clock.delta != TimeSpan::ZERO
                        && entry.deadline <= self.clock.time
                        && entry.frame < self.clock.frame
                }
                WaitCondition::Unscaled(_) => {
                    update
                        && entry.deadline <= self.clock.unscaled_time
                        && entry.frame < self.clock.frame
                }
            };
            if due {
                tasks.push(Task::Work(LifecycleWork {
                    script: entry.script,
                    message: ScriptMessage::Coroutine(id),
                }));
            }
        }
        tasks
    }
}
