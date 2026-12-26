//! The lane loop driven through a recording target, without a device.
use super::super::staging::{MapState, Pool};
use super::{Completion, Job, Lane, LaneTarget, SubmitJob, SubmittedCell};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Write(u32),
    Finish(u32),
    /// The transaction and the staging chunks it handed to the queue.
    Unmap(u64, Vec<u32>),
    Submit(u32),
    Remap(u64),
    Present(u32),
}
use Event::{Finish, Present, Remap, Submit, Unmap, Write};

/// Records every call. Writes, commands and drawables are numbered; a submission's index is the
/// number of its commands. Staging comes from a real chunk pool over numbered fake buffers.
struct Recorder {
    events: Arc<Mutex<Vec<Event>>>,
    pool: Arc<Mutex<Pool<u32>>>,
    /// Each submit waits here first, so a test can hold the lane before a submission.
    hold: Option<Arc<Barrier>>,
    /// Each present waits here twice before it is recorded, so a test can look at the lane while
    /// it is presenting.
    present_hold: Option<Arc<Barrier>>,
    panic_on: Option<u32>,
}
impl LaneTarget for Recorder {
    type Write = u32;
    type Commands = u32;
    type Finished = u32;
    type Staged = (u64, Vec<(u32, MapState)>);
    type Present = u32;
    type Index = u32;
    fn write(&mut self, write: u32) {
        self.events.lock().unwrap().push(Write(write));
    }
    fn finish(&mut self, commands: u32) -> u32 {
        self.events.lock().unwrap().push(Finish(commands));
        commands
    }
    fn unmap(&mut self, transaction: u64) -> Self::Staged {
        let chunks = self.pool.lock().unwrap().submit(transaction);
        self.events.lock().unwrap().push(Unmap(
            transaction,
            chunks.iter().map(|(buffer, _)| *buffer).collect(),
        ));
        (transaction, chunks)
    }
    fn submit(&mut self, finished: u32, completion: Completion) -> u32 {
        if let Some(hold) = &self.hold {
            hold.wait();
        }
        assert_ne!(self.panic_on, Some(finished), "recorder told to fail");
        self.events.lock().unwrap().push(Submit(finished));
        completion();
        finished
    }
    fn remap(&mut self, (transaction, chunks): Self::Staged) {
        for (_, state) in chunks {
            state.complete(true);
        }
        self.events.lock().unwrap().push(Remap(transaction));
    }
    fn present(&mut self, present: u32) {
        if let Some(hold) = &self.present_hold {
            hold.wait();
            hold.wait();
        }
        self.events.lock().unwrap().push(Present(present));
    }
}

struct Rig {
    lane: Lane<Recorder>,
    events: Arc<Mutex<Vec<Event>>>,
    pool: Arc<Mutex<Pool<u32>>>,
    lost: Arc<Mutex<Option<String>>>,
    completed: mpsc::Receiver<u32>,
    complete: mpsc::Sender<u32>,
}
impl Rig {
    fn new(hold: Option<Arc<Barrier>>, panic_on: Option<u32>) -> Self {
        Self::spawn(hold, None, panic_on)
    }
    fn spawn(
        hold: Option<Arc<Barrier>>,
        present_hold: Option<Arc<Barrier>>,
        panic_on: Option<u32>,
    ) -> Self {
        let events = Arc::default();
        let pool = Arc::default();
        let lost = Arc::default();
        let (complete, completed) = mpsc::channel();
        let recorder = Recorder {
            events: Arc::clone(&events),
            pool: Arc::clone(&pool),
            hold,
            present_hold,
            panic_on,
        };
        Self {
            lane: Lane::spawn(recorder, Arc::clone(&lost)),
            events,
            pool,
            lost,
            completed,
            complete,
        }
    }
    fn write(&self, write: u32) {
        self.lane.push(Job::Write(write));
    }
    fn submit(
        &self,
        commands: u32,
        transaction: u64,
        present: Option<u32>,
    ) -> Arc<SubmittedCell<u32>> {
        let submitted = Arc::<SubmittedCell<u32>>::default();
        let complete = self.complete.clone();
        self.lane.push(Job::Submit(SubmitJob {
            commands,
            transaction,
            present,
            completion: Box::new(move || complete.send(commands).unwrap()),
            submitted: Arc::clone(&submitted),
        }));
        submitted
    }
    fn flush(&self) -> Result<(), String> {
        let flushed = Arc::<SubmittedCell<()>>::default();
        self.lane.push(Job::Flush(Arc::clone(&flushed)));
        flushed.wait()
    }
    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }
    fn stage(&self, transaction: u64) -> u32 {
        let mut pool = self.pool.lock().unwrap();
        let created = u32::try_from(pool.statistics().chunks_created).unwrap() + 1;
        pool.reserve_aligned(transaction, 4, || u64::MAX, |_| created, 8)
            .buffer
    }
}

#[test]
fn jobs_execute_in_push_order() {
    let rig = Rig::new(None, None);
    rig.write(1);
    let first = rig.submit(1, 0, None);
    rig.write(2);
    let second = rig.submit(2, 0, None);
    rig.flush().unwrap();
    assert_eq!(
        rig.events(),
        [
            Write(1),
            Finish(1),
            Unmap(0, vec![]),
            Submit(1),
            Remap(0),
            Write(2),
            Finish(2),
            Unmap(0, vec![]),
            Submit(2),
            Remap(0),
        ]
    );
    assert_eq!((first.wait(), second.wait()), (Ok(1), Ok(2)));
    let completions: Vec<_> = rig.completed.try_iter().collect();
    assert_eq!(completions, [1, 2]);
}

#[test]
fn a_present_follows_its_own_submit_and_precedes_the_next_job() {
    let rig = Rig::new(None, None);
    rig.submit(1, 0, Some(10));
    rig.write(2);
    rig.submit(2, 0, Some(20));
    rig.flush().unwrap();
    let events = rig.events();
    let at = |event: Event| events.iter().position(|seen| *seen == event).unwrap();
    assert_eq!(at(Present(10)), at(Remap(0)) + 1);
    assert!(at(Submit(1)) < at(Present(10)));
    assert_eq!(at(Write(2)), at(Present(10)) + 1);
    assert_eq!(*events.last().unwrap(), Present(20));
    assert!(at(Submit(2)) < at(Present(20)));
}

/// The surface allows one acquired drawable: a caller that waits on a presenting job before it
/// acquires the next drawable must find the previous one presented.
#[test]
fn a_presenting_job_reports_its_outcome_only_after_its_present() {
    let presenting = Arc::new(Barrier::new(2));
    let rig = Rig::spawn(None, Some(Arc::clone(&presenting)), None);
    let submitted = rig.submit(1, 0, Some(10));
    // The lane is inside the present, after the submit. Observe, then release it before
    // asserting, so a failure does not leave the lane held.
    presenting.wait();
    let submitted_first = rig.events().contains(&Submit(1));
    let reported_while_presenting = submitted.get().is_some();
    presenting.wait();
    assert!(submitted_first);
    assert!(
        !reported_while_presenting,
        "the job reported its outcome before its drawable was presented"
    );
    assert_eq!(submitted.wait(), Ok(1));
    assert_eq!(rig.events().last(), Some(&Present(10)));
}

#[test]
fn index_blocks_until_the_target_has_submitted() {
    let hold = Arc::new(Barrier::new(2));
    let rig = Rig::new(Some(Arc::clone(&hold)), None);
    let submitted = rig.submit(7, 0, None);
    let flushed = Arc::<SubmittedCell<()>>::default();
    rig.lane.push(Job::Flush(Arc::clone(&flushed)));
    let waiter = {
        let submitted = Arc::clone(&submitted);
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || sender.send(submitted.wait()).unwrap());
        receiver
    };
    // Held before its submit: nothing reported yet, and the lane is not empty.
    assert!(waiter.recv_timeout(Duration::from_millis(100)).is_err());
    assert!(submitted.get().is_none());
    assert!(flushed.get().is_none());
    assert!(!rig.events().contains(&Submit(7)));
    hold.wait();
    assert_eq!(waiter.recv().unwrap(), Ok(7));
    assert_eq!(flushed.wait(), Ok(()));
    assert_eq!(rig.completed.recv().unwrap(), 7);
}

#[test]
fn a_panicking_target_reports_device_loss_for_every_later_job() {
    let rig = Rig::new(None, Some(2));
    let first = rig.submit(1, 0, None);
    let failing = rig.submit(2, 0, Some(20));
    rig.write(3);
    let later = rig.submit(3, 0, None);
    let flushed = rig.flush();
    assert_eq!(first.wait(), Ok(1));
    let loss = failing.wait().unwrap_err();
    assert!(loss.contains("recorder told to fail"), "{loss}");
    assert_eq!(later.wait(), Err(loss.clone()));
    assert_eq!(flushed, Err(loss.clone()));
    assert_eq!(rig.lost.lock().unwrap().as_deref(), Some(loss.as_str()));
    // A job pushed after the failure is failed too, never run.
    let pushed_after = rig.submit(4, 0, None);
    assert_eq!(pushed_after.wait(), Err(loss.clone()));
    assert_eq!(
        rig.events(),
        [
            Finish(1),
            Unmap(0, vec![]),
            Submit(1),
            Remap(0),
            Finish(2),
            Unmap(0, vec![])
        ]
    );
    let completions: Vec<_> = rig.completed.try_iter().collect();
    assert_eq!(completions, [1]);
}

#[test]
fn reported_device_loss_fails_queued_jobs_without_running_them() {
    let rig = Rig::new(None, None);
    *rig.lost.lock().unwrap() = Some("device lost: test".into());
    rig.write(1);
    let submitted = rig.submit(1, 0, Some(10));
    assert_eq!(submitted.wait(), Err("device lost: test".into()));
    assert_eq!(rig.flush(), Err("device lost: test".into()));
    assert!(rig.events().is_empty());
}

#[test]
fn staging_is_unmapped_before_its_submit_and_remapped_after() {
    let rig = Rig::new(None, None);
    let first = rig.stage(1);
    let cancelled = rig.stage(2);
    rig.pool.lock().unwrap().cancel(2);
    // The cancelled chunk is free again, so the next transaction records into it.
    let third = rig.stage(3);
    assert_eq!(third, cancelled);
    rig.submit(1, 1, None);
    // A submission that claims the cancelled transaction gets none of its chunks.
    rig.submit(2, 2, None);
    rig.submit(3, 3, None);
    rig.flush().unwrap();
    assert_eq!(
        rig.events(),
        [
            Finish(1),
            Unmap(1, vec![first]),
            Submit(1),
            Remap(1),
            Finish(2),
            Unmap(2, vec![]),
            Submit(2),
            Remap(2),
            Finish(3),
            Unmap(3, vec![third]),
            Submit(3),
            Remap(3),
        ]
    );
    // Remapped chunks return to the pool.
    let mut pool = rig.pool.lock().unwrap();
    pool.reserve_aligned(
        4,
        4,
        || u64::MAX,
        |_| unreachable!("a free chunk exists"),
        8,
    );
}

#[test]
fn dropping_the_lane_runs_every_job_pushed_before_the_drop() {
    let hold = Arc::new(Barrier::new(2));
    let rig = Rig::new(Some(Arc::clone(&hold)), None);
    let first = rig.submit(1, 0, None);
    rig.write(2);
    let second = rig.submit(2, 0, Some(20));
    let Rig { lane, events, .. } = rig;
    let releaser = std::thread::spawn(move || {
        hold.wait();
        hold.wait();
    });
    drop(lane);
    releaser.join().unwrap();
    assert_eq!((first.wait(), second.wait()), (Ok(1), Ok(2)));
    assert_eq!(events.lock().unwrap().last(), Some(&Present(20)));
}

/// The last authority can drop inside a completion the lane's own submit runs; the lane must not
/// wait for itself, and still runs the jobs queued behind that submission.
#[test]
fn dropping_the_lane_on_its_own_thread_does_not_wait_for_itself() {
    let slot = Arc::new(Mutex::new(None::<Lane<Recorder>>));
    let hold = Arc::new(Barrier::new(2));
    let rig = Rig::new(Some(Arc::clone(&hold)), None);
    let Rig { lane, events, .. } = rig;
    let submitted = Arc::<SubmittedCell<u32>>::default();
    let (dropped, on_lane) = mpsc::channel();
    let taken = Arc::clone(&slot);
    lane.push(Job::Submit(SubmitJob {
        commands: 1,
        transaction: 0,
        present: None,
        completion: Box::new(move || {
            drop(taken.lock().unwrap().take());
            dropped.send(()).unwrap();
        }),
        submitted: Arc::clone(&submitted),
    }));
    lane.push(Job::Write(2));
    *slot.lock().unwrap() = Some(lane);
    // The submit is held until the lane is in the slot, so the completion is its last owner.
    hold.wait();
    on_lane
        .recv_timeout(Duration::from_secs(10))
        .expect("dropping the lane inside its own completion never returned");
    assert!(slot.lock().unwrap().is_none());
    assert_eq!(submitted.wait(), Ok(1));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while events.lock().unwrap().last() != Some(&Write(2)) {
        assert!(
            std::time::Instant::now() < deadline,
            "the queued write never ran"
        );
        std::thread::yield_now();
    }
}

/// The lane runs in the main thread's user-interactive class, so CPU contention does not schedule
/// it behind other processes, and keeps its name for profilers.
#[cfg(target_vendor = "apple")]
#[test]
fn the_lane_runs_at_user_interactive_qos_under_its_name() {
    use objc2_foundation::{NSQualityOfService, NSThread};
    struct Probe(mpsc::Sender<(NSQualityOfService, Option<String>)>);
    impl LaneTarget for Probe {
        type Write = ();
        type Commands = ();
        type Finished = ();
        type Staged = ();
        type Present = ();
        type Index = ();
        fn write(&mut self, (): ()) {
            let thread = NSThread::currentThread();
            let name = thread.name().map(|name| name.to_string());
            self.0.send((thread.qualityOfService(), name)).unwrap();
        }
        fn finish(&mut self, (): ()) {}
        fn unmap(&mut self, _: u64) {}
        fn submit(&mut self, (): (), _: Completion) {}
        fn remap(&mut self, (): ()) {}
        fn present(&mut self, (): ()) {}
    }
    let (sender, seen) = mpsc::channel();
    let lane = Lane::spawn(Probe(sender), Arc::default());
    lane.push(Job::Write(()));
    assert_eq!(
        seen.recv_timeout(Duration::from_secs(10)).unwrap(),
        (
            NSQualityOfService::UserInteractive,
            Some("render submission lane".into())
        )
    );
}
