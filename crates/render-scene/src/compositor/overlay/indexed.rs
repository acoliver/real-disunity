#[cfg(test)]
use std::marker::PhantomData;
#[cfg(test)]
use std::sync::Arc;

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Vec<IndexedCommand>>> = const { std::cell::RefCell::new(None) };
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
            *active = Some(Vec::new());
            Some(Self {
                _not_send: PhantomData,
            })
        })
    }

    /// Ends the scope and returns the rows it recorded. The scope is dropped here, as before;
    /// naming the drop keeps the consumption explicit.
    pub(crate) fn finish(self) -> Option<Vec<IndexedCommand>> {
        let commands = ACTIVE.with(|active| active.try_borrow_mut().ok()?.take());
        drop(self);
        commands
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
            && let Some(commands) = active.as_mut()
        {
            commands.push(command);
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
