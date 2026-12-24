//! Bounded submission admission. Polling and waiting are explicit host decisions.
#[cfg(test)]
mod concurrency;
use crate::PoisonedMutexGuard;
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// The most frames a [`FrameAdmission`] lets be in flight at once.
pub const MAX_FRAMES_IN_FLIGHT: usize = 3;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AdmissionError {
    #[error("frames in flight must be in 1..=3")]
    Capacity,
    #[error("all frame slots are reserved or in flight")]
    WouldBlock,
}

#[derive(Debug)]
struct Pending {
    slot: usize,
    ticket: CompletionTicket,
}

#[derive(Debug)]
struct State {
    // Pending slots are preallocated. Tracking disarms the admission only after insertion;
    // retirement frees the same in-bounds slot immediately after removing its ticket.
    occupied: Vec<bool>,
    pending: VecDeque<Pending>,
}

/// Cloneable submission authority for one queue. Reservations count before encoding.
/// All submissions on that queue must use this authority, including unrelated work.
#[derive(Clone, Debug)]
pub struct FrameAdmission {
    state: Arc<Mutex<State>>,
    submission: Arc<Mutex<()>>,
}

/// Dropping an unsubmitted reservation releases its slot without submitting any work.
#[derive(Debug)]
pub struct Admission {
    owner: FrameAdmission,
    slot: usize,
    armed: bool,
}
impl Admission {
    pub fn slot(&self) -> usize {
        self.slot
    }
}
impl Drop for Admission {
    fn drop(&mut self) {
        if self.armed {
            self.owner.state.lock().into_inner_or_poison().occupied[self.slot] = false;
        }
    }
}

/// Identifies exactly one submission, never an implicit wait for the entire queue.
#[derive(Clone, Debug)]
pub struct CompletionTicket {
    submission: crate::submission::Submitted,
    completed: Arc<AtomicBool>,
}
impl CompletionTicket {
    /// Whether `other` shares this exact callback completion state.
    #[cfg(feature = "test-support")]
    pub fn same_callback_owner(&self, other: &Self) -> bool {
        same_completion_callback_owner(&self.completed, &other.completed)
    }

    /// The pushed submission, whose queue index exists once the lane has submitted it.
    pub fn submitted(&self) -> &crate::submission::Submitted {
        &self.submission
    }
    /// The queue's index for this submission; blocks until the lane has submitted it and
    /// presented its drawable, if it carried one.
    ///
    /// # Errors
    /// `DeviceLost` when the device was lost before the lane submitted it.
    pub fn submission(&self) -> Result<wgpu::SubmissionIndex, crate::submission::SubmitError> {
        self.submission.index()
    }
    pub fn is_complete(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
    /// Waits for the lane to submit this work, then for the GPU to finish it.
    ///
    /// # Errors
    /// `DeviceLost` when the lane failed or the device was lost while waiting.
    pub fn wait(&self, device: &wgpu::Device) -> Result<(), crate::submission::SubmitError> {
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(self.submission()?),
                timeout: None,
            })
            .map_err(|error| crate::submission::SubmitError::DeviceLost(error.to_string()))?;
        Ok(())
    }
}

#[cfg(feature = "test-support")]
fn same_completion_callback_owner(left: &Arc<AtomicBool>, right: &Arc<AtomicBool>) -> bool {
    Arc::ptr_eq(left, right)
}

impl FrameAdmission {
    pub fn new(capacity: usize) -> Result<Self, AdmissionError> {
        if !(1..=MAX_FRAMES_IN_FLIGHT).contains(&capacity) {
            return Err(AdmissionError::Capacity);
        }
        Ok(Self {
            state: Arc::new(Mutex::new(State {
                occupied: vec![false; capacity],
                pending: VecDeque::with_capacity(capacity),
            })),
            submission: Arc::new(Mutex::new(())),
        })
    }

    /// Nonblocking, including when called repeatedly by an input/event loop.
    pub fn try_acquire(&self) -> Result<Admission, AdmissionError> {
        self.retire();
        let mut state = self.state.lock().into_inner_or_poison();
        let slot = state
            .occupied
            .iter()
            .position(|occupied| !occupied)
            .ok_or(AdmissionError::WouldBlock)?;
        state.occupied[slot] = true;
        Ok(Admission {
            owner: self.clone(),
            slot,
            armed: true,
        })
    }

    /// The sole steady-state submission boundary. Wake must not block the callback.
    pub fn submit(
        &self,
        mut admission: Admission,
        authority: &crate::submission::SubmissionAuthority,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
        wake: impl FnOnce() + Send + 'static,
    ) -> CompletionTicket {
        assert!(
            Arc::ptr_eq(&self.state, &admission.owner.state),
            "foreign admission"
        );
        let _submission = self.submission.lock().unwrap();
        let completed = Arc::new(AtomicBool::new(false));
        let completion = Arc::clone(&completed);
        let submitted = authority
            .push_commands(
                commands,
                None,
                Some(Box::new(move || {
                    completion.store(true, Ordering::Release);
                    wake();
                })),
            )
            .expect("submission admission");
        self.track(&mut admission, submitted, completed)
    }

    /// Submits with a host-controlled completion acknowledgment, then presents `present`.
    /// Once the GPU has finished this work the lane calls `acknowledge` with the callback that
    /// completes the ticket; the host decides when to invoke it. `acknowledge` must not block.
    pub fn submit_with_completion(
        &self,
        mut admission: Admission,
        authority: &crate::submission::SubmissionAuthority,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
        present: Option<wgpu::SurfaceTexture>,
        acknowledge: impl FnOnce(crate::submission::Completion) + Send + 'static,
    ) -> CompletionTicket {
        assert!(
            Arc::ptr_eq(&self.state, &admission.owner.state),
            "foreign admission"
        );
        // Separate from retirement state: a completion wake may inspect or retire slots.
        let _submission = self.submission.lock().unwrap();
        let completed = Arc::new(AtomicBool::new(false));
        let completion = Arc::clone(&completed);
        let submitted = authority
            .push_commands(
                commands,
                present,
                Some(Box::new(move || {
                    acknowledge(Box::new(move || {
                        completion.store(true, Ordering::Release);
                    }));
                })),
            )
            .expect("submission admission");
        self.track(&mut admission, submitted, completed)
    }

    /// Associates a consuming prepared frame with this admitted flight slot.
    /// Completion registration always uses the authority owned by the frame.
    /// An independent completion authority cannot be supplied:
    /// ```compile_fail
    /// use worldrunner_render_gpu::{flight::{FrameAdmission, Admission}, submission::{PreparedFrame, SubmissionAuthority}};
    /// fn submit(flights: &FrameAdmission, admission: Admission, frame: PreparedFrame, other: &SubmissionAuthority) {
    ///     flights.submit_prepared(admission, frame, None, other);
    /// }
    /// ```
    ///
    /// Pushes the frame to the submission lane and returns without waiting for its submission;
    /// the lane presents `present` right after submitting the frame.
    pub fn submit_prepared(
        &self,
        mut admission: Admission,
        prepared: crate::submission::PreparedFrame,
        present: Option<wgpu::SurfaceTexture>,
    ) -> Result<CompletionTicket, crate::submission::SubmitError> {
        assert!(
            Arc::ptr_eq(&self.state, &admission.owner.state),
            "foreign admission"
        );
        let _submission = self.submission.lock().unwrap();
        let completed = Arc::new(AtomicBool::new(false));
        let completion = Arc::clone(&completed);
        let submitted = prepared.enqueue(
            present,
            Some(Box::new(move || completion.store(true, Ordering::Release))),
        )?;
        Ok(self.track(&mut admission, submitted, completed))
    }

    fn track(
        &self,
        admission: &mut Admission,
        submission: crate::submission::Submitted,
        completed: Arc<AtomicBool>,
    ) -> CompletionTicket {
        let ticket = CompletionTicket {
            submission,
            completed,
        };
        let mut state = self.state.lock().into_inner_or_poison();
        state.pending.push_back(Pending {
            slot: admission.slot,
            ticket: ticket.clone(),
        });
        admission.armed = false;
        ticket
    }

    pub fn retire(&self) {
        let mut state = self.state.lock().into_inner_or_poison();
        while let Some(pending) = state
            .pending
            .pop_front_if(|pending| pending.ticket.is_complete())
        {
            state.occupied[pending.slot] = false;
        }
    }

    pub fn oldest(&self) -> Option<CompletionTicket> {
        self.retire();
        self.state
            .lock()
            .into_inner_or_poison()
            .pending
            .front()
            .map(|pending| pending.ticket.clone())
    }

    /// The first incomplete submission in submission order, chosen in one pass under the queue
    /// lock without retiring, waiting or polling. A ticket that completes after the choice still
    /// reads as complete; a later one is never hidden behind it.
    pub fn oldest_incomplete(&self) -> Option<CompletionTicket> {
        self.state
            .lock()
            .into_inner_or_poison()
            .pending
            .iter()
            .find(|pending| !pending.ticket.is_complete())
            .map(|pending| pending.ticket.clone())
    }

    /// Whether `try_acquire` would admit a frame now, after retiring completed submissions.
    pub fn has_free_slot(&self) -> bool {
        self.retire();
        self.state
            .lock()
            .into_inner_or_poison()
            .occupied
            .iter()
            .any(|occupied| !*occupied)
    }

    pub fn is_idle(&self) -> bool {
        self.retire();
        !self
            .state
            .lock()
            .into_inner_or_poison()
            .occupied
            .iter()
            .any(|occupied| *occupied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_are_bounded_and_cancellation_releases_only_its_slot() {
        for capacity in 1..=MAX_FRAMES_IN_FLIGHT {
            let flight = FrameAdmission::new(capacity).unwrap();
            let mut reservations: Vec<_> = (0..capacity)
                .map(|_| flight.try_acquire().unwrap())
                .collect();
            for _ in 0..8 {
                assert_eq!(
                    flight.try_acquire().unwrap_err(),
                    AdmissionError::WouldBlock
                );
            }
            assert!(!flight.has_free_slot());
            let released = reservations.pop().unwrap();
            let slot = released.slot();
            drop(released);
            assert!(flight.has_free_slot());
            assert_eq!(flight.try_acquire().unwrap().slot(), slot);
            drop(reservations);
            assert!(flight.is_idle());
        }
        assert!(matches!(
            FrameAdmission::new(0),
            Err(AdmissionError::Capacity)
        ));
        assert!(matches!(
            FrameAdmission::new(4),
            Err(AdmissionError::Capacity)
        ));
    }

    #[test]
    fn two_submissions_overlap_and_third_requires_oldest_completion() {
        let (device, queue) = crate::test_support::fresh_device();
        let authority = crate::submission::SubmissionAuthority::new(queue.clone());
        let flight = FrameAdmission::new(2).unwrap();
        let mut first = flight.try_acquire().unwrap();
        let mut second = flight.try_acquire().unwrap();
        let first_slot = first.slot();
        let (send_a, done_a) = std::sync::mpsc::channel();
        let (send_b, done_b) = std::sync::mpsc::channel();
        let completed_a = Arc::<AtomicBool>::default();
        let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
        let notify = Arc::clone(&completed_a);
        let submitted = prepared
            .enqueue(None, Some(Box::new(move || send_a.send(notify).unwrap())))
            .unwrap();
        let a = flight.track(&mut first, submitted, Arc::clone(&completed_a));
        let completed_b = Arc::<AtomicBool>::default();
        let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
        let notify = Arc::clone(&completed_b);
        let submitted = prepared
            .enqueue(None, Some(Box::new(move || send_b.send(notify).unwrap())))
            .unwrap();
        let b = flight.track(&mut second, submitted, Arc::clone(&completed_b));
        // Explicitly dispatch real queue callbacks, independent of GPU speed or implicit polling.
        assert!(!a.is_complete());
        assert!(!b.is_complete());
        assert_eq!(
            flight.try_acquire().unwrap_err(),
            AdmissionError::WouldBlock
        );
        a.wait(&device).unwrap();
        done_a.recv().unwrap().store(true, Ordering::Release);
        assert!(a.is_complete());
        assert!(!b.is_complete());
        let third = flight.try_acquire().unwrap();
        assert_eq!(third.slot(), first_slot);
        b.wait(&device).unwrap();
        done_b.recv().unwrap().store(true, Ordering::Release);
        drop(third);
        assert!(flight.is_idle());
    }

    #[test]
    fn the_prior_submission_is_the_first_incomplete_ticket_in_one_selection() {
        let (device, queue) = crate::test_support::fresh_device();
        let authority = crate::submission::SubmissionAuthority::new(queue.clone());
        let flight = FrameAdmission::new(2).unwrap();
        let mut tickets = Vec::new();
        for _ in 0..2 {
            let mut admission = flight.try_acquire().unwrap();
            let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
            let submitted = prepared.enqueue(None, None).unwrap();
            let completed = Arc::<AtomicBool>::default();
            let ticket = flight.track(&mut admission, submitted, Arc::clone(&completed));
            tickets.push((ticket, completed));
        }
        let [(a, done_a), (b, done_b)] = <[_; 2]>::try_from(tickets).ok().unwrap();
        let selected = |flight: &FrameAdmission| flight.oldest_incomplete().map(|t| t.completed);
        assert!(Arc::ptr_eq(&selected(&flight).unwrap(), &done_a));

        // A completes after `oldest` retired the queue but before its status is read: the
        // two-step selection reports nothing pending although B still is.
        let front = flight.oldest();
        done_a.store(true, Ordering::Release);
        assert!(front.is_some_and(|ticket| ticket.is_complete()));
        assert!(Arc::ptr_eq(&selected(&flight).unwrap(), &done_b));

        done_b.store(true, Ordering::Release);
        assert!(selected(&flight).is_none());
        a.wait(&device).unwrap();
        b.wait(&device).unwrap();
        assert!(flight.is_idle());
    }
}
