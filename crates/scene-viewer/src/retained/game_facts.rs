//! The facts a game's scene receiver returned with its submitted frames.

use std::any::Any;

/// The latest facts of the installed scene, and whether they still describe the newest frame.
#[derive(Default)]
pub(crate) struct GameFacts {
    /// Main keeps the latest value here. The renderer holds only one it has not returned yet.
    pub(crate) latest: Option<Box<dyn Any + Send>>,
    /// False from the start of an encode until that frame is submitted.
    pub(crate) current: bool,
}

impl GameFacts {
    pub(crate) fn get<T: Any>(&self) -> Option<&T> {
        self.latest.as_deref()?.downcast_ref()
    }

    /// Moves the value the renderer has not returned yet into its next returns.
    pub(crate) fn take_returned(&mut self) -> Self {
        Self {
            latest: self.latest.take(),
            current: self.current,
        }
    }

    /// Applies what the renderer returned; a return without facts keeps the earlier ones.
    pub(crate) fn apply(&mut self, returned: Self) {
        if returned.latest.is_some() {
            self.latest = returned.latest;
        }
        self.current = returned.current;
    }
}
