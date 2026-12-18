//! The handle a synchronous caller uses to wait for the render thread.

use crate::ViewerError;
use std::sync::Arc;

type DrainFn = dyn Fn() -> Result<(), ViewerError> + Send + Sync;

/// Waits until the render thread has finished every packet sent so far.
///
/// Play's synchronous flush calls it before it executes, because the flush shares the submission
/// authority with the frame being prepared and reads what the previous frame wrote. A handle with
/// no render thread behind it (`none`) returns at once.
#[derive(Clone)]
pub struct RenderDrain(Option<Arc<DrainFn>>);

impl RenderDrain {
    /// A handle with no render thread to wait for.
    #[must_use]
    pub fn none() -> Self {
        Self(None)
    }

    /// A handle that waits by calling `drain`.
    #[must_use]
    pub fn new(drain: impl Fn() -> Result<(), ViewerError> + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(drain)))
    }

    /// Blocks until every packet sent before this call has been worked on.
    ///
    /// # Errors
    /// The error the drain function reports, such as a render thread that has ended.
    pub fn drain(&self) -> Result<(), ViewerError> {
        self.0.as_ref().map_or(Ok(()), |drain| drain())
    }

    /// Whether a render thread stands behind this handle.
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.0.is_some()
    }
}

impl Default for RenderDrain {
    fn default() -> Self {
        Self::none()
    }
}

impl std::fmt::Debug for RenderDrain {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RenderDrain")
            .field("attached", &self.0.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::RenderDrain;
    use crate::ViewerError;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
    const _: () = assert_send_sync_clone::<RenderDrain>();

    #[test]
    fn a_handle_with_no_render_thread_returns_at_once() {
        assert!(RenderDrain::none().drain().is_ok());
        assert!(RenderDrain::default().drain().is_ok());
    }

    #[test]
    fn a_handle_calls_its_function_each_time_and_clones_share_it() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let drain = RenderDrain::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        drain.drain().unwrap();
        drain.clone().drain().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_handle_reports_the_error_of_its_function() {
        let drain = RenderDrain::new(|| Err(ViewerError::Driver("render thread ended".into())));
        let error = drain.drain().unwrap_err();
        assert!(error.to_string().contains("render thread ended"));
    }
}
