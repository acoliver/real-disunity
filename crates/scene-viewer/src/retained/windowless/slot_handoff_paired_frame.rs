use super::WindowlessRetained;
use crate::ViewerError;
#[cfg(target_os = "linux")]
use {
    crate::renderer::ExpectedPending,
    std::{cell::RefCell, time::Instant},
    worldrunner_render_gpu::flight::CompletionTicket,
    worldrunner_render_post::contracts::PairedMaps,
};

#[path = "paired_frame/sequence.rs"]
mod sequence;

impl WindowlessRetained<'_> {
    /// Authenticate and unlock the original Pending before returning its pair.
    /// The absolute deadline is checked before the frame, before Pending authentication,
    /// after authentication, and after unlock. A guard left in the slot on failure is cleanup-only.
    #[cfg(target_os = "linux")]
    pub(crate) fn paired_frame_pending<const N: usize>(
        &mut self,
        expected: &ExpectedPending,
        submitted_maps: &RefCell<Option<PairedMaps<N>>>,
        deadline: Instant,
    ) -> Result<(CompletionTicket, PairedMaps<N>), ViewerError> {
        self.ensure_open()?;
        self.paired_frame_pending_at(expected, submitted_maps, deadline, Instant::now)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn paired_frame_pending_at<const N: usize>(
        &mut self,
        expected: &ExpectedPending,
        submitted_maps: &RefCell<Option<PairedMaps<N>>>,
        deadline: Instant,
        now: impl FnMut() -> Instant,
    ) -> Result<(CompletionTicket, PairedMaps<N>), ViewerError> {
        let now = RefCell::new(now);
        let check_deadline = || {
            if now.borrow_mut()() >= deadline {
                Err(ViewerError::Driver("paired frame deadline expired".into()))
            } else {
                Ok(())
            }
        };
        check_deadline()?;
        let borrow_maps = || {
            submitted_maps
                .try_borrow_mut()
                .map_err(|_| ViewerError::Driver("paired maps slot still borrowed".into()))
        };
        // Check exclusive access without retaining it across the frame that publishes the guard.
        if borrow_maps()?.is_some() {
            return Err(ViewerError::Driver(
                "paired maps slot already occupied".into(),
            ));
        }
        sequence::one_frame(
            self,
            expected.frame,
            Self::paired_cursors,
            |run| {
                check_deadline()?;
                let submitted = run.frame()?;
                check_deadline()?;
                Ok((submitted, run.is_closed()))
            },
            |run| {
                check_deadline()?;
                let maps = borrow_maps()?
                    .take()
                    .ok_or_else(|| ViewerError::Driver("paired maps were not armed".into()))?;
                let ticket =
                    run.renderer
                        .paired_pending_ticket(&run.session.host, expected, &maps)?;
                check_deadline()?;
                run.session
                    .paired_delivery_unlock(expected)
                    .map_err(|()| ViewerError::Driver("paired delivery unlock refused".into()))?;
                check_deadline()?;
                Ok((ticket, maps))
            },
        )
        .map_err(|fault| match fault {
            sequence::Fault::Original(error) => error,
            other => ViewerError::Driver(format!("paired frame: {other:?}")),
        })
    }
}
