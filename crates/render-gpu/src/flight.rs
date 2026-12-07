//! Bounded submission admission. Polling and waiting are explicit host decisions.
#[cfg(test)]
mod concurrency;
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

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
    slot: Option<usize>,
}
impl Admission {
    pub fn slot(&self) -> usize {
        self.slot.expect("unconsumed admission")
    }
}
impl Drop for Admission {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            self.owner.state.lock().unwrap().occupied[slot] = false;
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

    fn complete(&self, wake: impl FnOnce()) {
        self.completed.store(true, Ordering::Release);
        wake();
    }

    /// The pushed submission, whose queue index exists once the lane has submitted it.
    pub fn submitted(&self) -> &crate::submission::Submitted {
        &self.submission
    }
    /// The queue's index for this submission; blocks until the lane has submitted it.
    ///
    /// # Panics
    /// When the device was lost before the lane submitted it.
    pub fn submission(&self) -> wgpu::SubmissionIndex {
        self.submission
            .index()
            .expect("the submission lane submitted this ticket's work")
    }
    pub fn is_complete(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
    pub fn wait(&self, device: &wgpu::Device) -> Result<(), wgpu::PollError> {
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(self.submission()),
            timeout: None,
        })?;
        Ok(())
    }
}

#[cfg(feature = "test-support")]
fn same_completion_callback_owner(left: &Arc<AtomicBool>, right: &Arc<AtomicBool>) -> bool {
    Arc::ptr_eq(left, right)
}

impl FrameAdmission {
    pub fn new(capacity: usize) -> Result<Self, AdmissionError> {
        if !(1..=3).contains(&capacity) {
            return Err(AdmissionError::Capacity);
        }
        Ok(Self {
            state: Arc::new(Mutex::new(State {
                occupied: vec![false; capacity],
                pending: VecDeque::new(),
            })),
            submission: Arc::new(Mutex::new(())),
        })
    }

    /// Nonblocking, including when called repeatedly by an input/event loop.
    pub fn try_acquire(&self) -> Result<Admission, AdmissionError> {
        self.retire();
        let mut state = self.state.lock().unwrap();
        let slot = state
            .occupied
            .iter()
            .position(|occupied| !occupied)
            .ok_or(AdmissionError::WouldBlock)?;
        state.occupied[slot] = true;
        Ok(Admission {
            owner: self.clone(),
            slot: Some(slot),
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
            .enqueue_commands(
                commands,
                Some(Box::new(move || {
                    completion.store(true, Ordering::Release);
                    wake();
                })),
            )
            .expect("submission admission");
        self.track(&mut admission, submitted, completed)
    }

    /// Submits with a host-controlled completion registration boundary.
    /// Register must return without waiting and invoke completion only after this work finishes.
    pub fn submit_with_completion(
        &self,
        mut admission: Admission,
        authority: &crate::submission::SubmissionAuthority,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
        register: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> CompletionTicket {
        assert!(
            Arc::ptr_eq(&self.state, &admission.owner.state),
            "foreign admission"
        );
        // Separate from retirement state: a completion wake may inspect or retire slots.
        let _submission = self.submission.lock().unwrap();
        let submitted = authority
            .enqueue_commands(commands, None)
            .expect("submission admission");
        // The host registers on the queue, so the lane must have submitted this work first.
        submitted.index().expect("submission admission");
        let ticket = self.track(&mut admission, submitted, Arc::new(AtomicBool::new(false)));
        let completed = ticket.clone();
        register(Box::new(move || completed.complete(|| {})));
        ticket
    }

    /// Associates a consuming prepared frame with this admitted flight slot.
    /// Completion registration always uses the authority owned by the frame.
    /// An independent completion authority cannot be supplied:
    /// ```compile_fail
    /// use worldrunner_render_gpu::{flight::{FrameAdmission, Admission}, submission::{PreparedFrame, SubmissionAuthority}};
    /// fn submit(flights: &FrameAdmission, admission: Admission, frame: PreparedFrame, other: &SubmissionAuthority) {
    ///     flights.submit_prepared(admission, frame, other);
    /// }
    /// ```
    ///
    /// Returns once the lane has submitted the frame, so a caller may present on the queue
    /// afterwards.
    pub fn submit_prepared(
        &self,
        admission: Admission,
        prepared: crate::submission::PreparedFrame,
    ) -> Result<CompletionTicket, crate::submission::SubmitError> {
        self.push_prepared(admission, prepared, None, true)
    }

    /// Pushes the frame to the submission lane and returns without waiting for its submission;
    /// the lane presents `present` right after submitting the frame.
    pub fn submit_presenting(
        &self,
        admission: Admission,
        prepared: crate::submission::PreparedFrame,
        present: Option<wgpu::SurfaceTexture>,
    ) -> Result<CompletionTicket, crate::submission::SubmitError> {
        self.push_prepared(admission, prepared, present, false)
    }

    fn push_prepared(
        &self,
        mut admission: Admission,
        prepared: crate::submission::PreparedFrame,
        present: Option<wgpu::SurfaceTexture>,
        wait_submitted: bool,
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
        if wait_submitted {
            submitted.index()?;
        }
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
        self.state.lock().unwrap().pending.push_back(Pending {
            slot: admission.slot.take().expect("unconsumed admission"),
            ticket: ticket.clone(),
        });
        ticket
    }

    pub fn retire(&self) {
        let mut state = self.state.lock().unwrap();
        while state
            .pending
            .front()
            .is_some_and(|pending| pending.ticket.is_complete())
        {
            let pending = state.pending.pop_front().unwrap();
            state.occupied[pending.slot] = false;
        }
    }

    pub fn oldest(&self) -> Option<CompletionTicket> {
        self.retire();
        self.state
            .lock()
            .unwrap()
            .pending
            .front()
            .map(|pending| pending.ticket.clone())
    }

    /// Whether `try_acquire` would admit a frame now, after retiring completed submissions.
    pub fn has_free_slot(&self) -> bool {
        self.retire();
        self.state
            .lock()
            .unwrap()
            .occupied
            .iter()
            .any(|occupied| !*occupied)
    }

    pub fn is_idle(&self) -> bool {
        self.retire();
        !self
            .state
            .lock()
            .unwrap()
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
        for capacity in 1..=3 {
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
        let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
        let submitted = prepared.enqueue(None, None).unwrap();
        submitted.index().unwrap();
        let a = flight.track(&mut first, submitted, Arc::default());
        let completion_a = a.clone();
        authority.queue().on_submitted_work_done(move || {
            send_a.send(completion_a).unwrap();
        });
        let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
        let submitted = prepared.enqueue(None, None).unwrap();
        submitted.index().unwrap();
        let b = flight.track(&mut second, submitted, Arc::default());
        let completion_b = b.clone();
        authority.queue().on_submitted_work_done(move || {
            send_b.send(completion_b).unwrap();
        });
        // Explicitly dispatch real queue callbacks, independent of GPU speed or implicit polling.
        assert!(!a.is_complete());
        assert!(!b.is_complete());
        assert_eq!(
            flight.try_acquire().unwrap_err(),
            AdmissionError::WouldBlock
        );
        a.wait(&device).unwrap();
        done_a.recv().unwrap().complete(|| {});
        assert!(a.is_complete());
        assert!(!b.is_complete());
        let third = flight.try_acquire().unwrap();
        assert_eq!(third.slot(), first_slot);
        b.wait(&device).unwrap();
        done_b.recv().unwrap().complete(|| {});
        drop(third);
        assert!(flight.is_idle());
    }
}
