//! What a feature's draws hand back to it.
//!
//! A draw records commands and nothing else: it neither publishes nor stages. What it counted
//! comes back as a value, which the executor gives to the same feature's
//! [`PreparedFeature::finish_draws`](super::PreparedFeature::finish_draws) on the recording
//! thread, in plan order, together with the entry that drew it. That keeps a draw free of shared
//! mutable state, so a frame's passes can be recorded on any thread.
use super::PassEntry;
use std::any::Any;

/// What one draw returned: nothing, or one value of the feature's own type.
#[derive(Default)]
#[must_use = "return the draw's record so that its feature sees it"]
pub struct DrawRecord {
    value: Option<Box<dyn Any + Send>>,
    failure: Option<super::FrameError>,
}

impl DrawRecord {
    /// A draw that counted `value`.
    pub fn new<T: Any + Send>(value: T) -> Self {
        Self {
            value: Some(Box::new(value)),
            failure: None,
        }
    }

    /// A draw that could not record its commands.
    pub fn failed(error: super::FrameError) -> Self {
        Self {
            value: None,
            failure: Some(error),
        }
    }

    /// A draw with nothing to report.
    pub const fn none() -> Self {
        Self {
            value: None,
            failure: None,
        }
    }
}

impl From<Result<(), super::FrameError>> for DrawRecord {
    fn from(result: Result<(), super::FrameError>) -> Self {
        match result {
            Ok(()) => Self::none(),
            Err(error) => Self::failed(error),
        }
    }
}

impl std::fmt::Debug for DrawRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawRecord")
            .field("value", &self.value.as_ref().map(|_| "value"))
            .field("failure", &self.failure)
            .finish()
    }
}

/// The records one feature's draws returned in one frame, each with the entry it was drawn in,
/// in plan order. Draws that returned [`DrawRecord::none`] leave nothing.
#[derive(Default)]
pub struct DrawRecords {
    values: Vec<(PassEntry, Box<dyn Any + Send>)>,
    failure: Option<super::FrameError>,
}

impl DrawRecords {
    /// Keeps what the draw in `entry` returned.
    pub(crate) fn push(&mut self, entry: PassEntry, record: DrawRecord) {
        if self.failure.is_none() {
            self.failure = record.failure;
        }
        if let Some(value) = record.value {
            self.values.push((entry, value));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// The first recording failure returned by this feature, if any.
    pub fn failure(&self) -> Option<&super::FrameError> {
        self.failure.as_ref()
    }

    /// Every record as a `T`, with its entry, in plan order.
    ///
    /// # Panics
    ///
    /// When a record is not a `T`: a feature reads back only what its own draws returned.
    pub fn into_typed<T: Any>(self) -> impl Iterator<Item = (PassEntry, T)> {
        self.values.into_iter().map(|(entry, value)| {
            let value = value.downcast::<T>().unwrap_or_else(|_| {
                panic!(
                    "a draw in {entry:?} returned another type than {}",
                    std::any::type_name::<T>()
                )
            });
            (entry, *value)
        })
    }
}

impl std::fmt::Debug for DrawRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.values.iter().map(|(entry, _)| entry))
            .finish()
    }
}

/// Fails to compile unless `T` may be shared with and sent to another thread: the draw contract
/// asks it of every prepared feature and of everything a draw reads.
pub const fn assert_send_sync<T: ?Sized + Send + Sync>() {}

#[cfg(test)]
#[path = "drawn_tests.rs"]
mod tests;
