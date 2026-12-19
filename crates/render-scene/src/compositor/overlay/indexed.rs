#[cfg(test)]
use std::marker::PhantomData;
#[cfg(test)]
use std::sync::Arc;

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Recording>> = const { std::cell::RefCell::new(None) };
    static REPEATS_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What a scope has seen of one overlay pass: its draws and the state it set.
#[derive(Debug, Default)]
pub struct Recording {
    pub commands: Vec<IndexedCommand>,
    pub sets: SetCounts,
}

/// How many times the pass was told to set each kind of state, by bind group index and vertex
/// buffer slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetCounts {
    pub scissor: u32,
    pub pipeline: u32,
    pub bind_groups: [u32; 4],
    pub vertex_buffers: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub enum SetKind {
    Scissor,
    Pipeline,
    BindGroup(u32),
    VertexBuffer(u32),
}

impl SetCounts {
    fn count(&mut self, kind: SetKind) {
        match kind {
            SetKind::Scissor => self.scissor += 1,
            SetKind::Pipeline => self.pipeline += 1,
            SetKind::BindGroup(index) => self.bind_groups[index as usize] += 1,
            SetKind::VertexBuffer(slot) => self.vertex_buffers[slot as usize] += 1,
        }
    }
}

/// Records one set call the overlay pass issued.
pub fn record_set(kind: SetKind) {
    ACTIVE.with(|active| {
        if let Ok(mut active) = active.try_borrow_mut()
            && let Some(recording) = active.as_mut()
        {
            recording.sets.count(kind);
        }
    });
}

/// Runs `action` with every set call issued, including repeats of the state the pass already
/// has, so a test can compare the frame with the one the deduplicated calls draw.
#[cfg(test)]
pub(crate) fn keeping_repeated_sets<T>(action: impl FnOnce() -> T) -> T {
    REPEATS_KEPT.set(true);
    let result = action();
    REPEATS_KEPT.set(false);
    result
}

pub fn repeats_are_kept() -> bool {
    REPEATS_KEPT.get()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedCommand {
    pub depth_tested: bool,
    pub scissor: [u32; 4],
    pub index_count: u32,
    pub instances: u32,
}

#[cfg(test)]
pub(crate) struct Scope {
    _not_send: PhantomData<Arc<()>>,
}

#[cfg(test)]
impl Scope {
    pub(crate) fn begin() -> Option<Self> {
        ACTIVE.with(|active| {
            let mut active = active.try_borrow_mut().ok()?;
            if active.is_some() {
                return None;
            }
            *active = Some(Recording::default());
            Some(Self {
                _not_send: PhantomData,
            })
        })
    }

    /// Ends the scope and returns the rows it recorded. The scope is dropped here, as before;
    /// naming the drop keeps the consumption explicit.
    pub(crate) fn finish(self) -> Option<Vec<IndexedCommand>> {
        self.finish_recording().map(|recording| recording.commands)
    }

    pub(crate) fn finish_recording(self) -> Option<Recording> {
        let recording = ACTIVE.with(|active| active.try_borrow_mut().ok()?.take());
        drop(self);
        recording
    }
}

#[cfg(test)]
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|active| {
            if let Ok(mut active) = active.try_borrow_mut() {
                active.take();
            }
        });
    }
}

pub fn record(command: IndexedCommand) {
    ACTIVE.with(|active| {
        if let Ok(mut active) = active.try_borrow_mut()
            && let Some(recording) = active.as_mut()
        {
            recording.commands.push(command);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{IndexedCommand, Scope, record};

    #[test]
    fn scoped_indexed_rows_are_isolated_and_unwind_clears_scope() {
        let scope = Scope::begin().expect("first scope arms");
        assert!(Scope::begin().is_none());
        record(row(6));
        assert_eq!(scope.finish(), Some(vec![row(6)]));
        record(row(3));
        assert_eq!(
            Scope::begin().expect("finished scope is cleared").finish(),
            Some(Vec::new())
        );

        let scope = Scope::begin().expect("scope arms");
        record(row(6));
        drop(scope);
        assert_eq!(
            Scope::begin().expect("dropped scope is cleared").finish(),
            Some(Vec::new())
        );
    }

    fn row(index_count: u32) -> IndexedCommand {
        IndexedCommand {
            depth_tested: false,
            scissor: [0, 0, 32, 32],
            index_count,
            instances: 1,
        }
    }
}
