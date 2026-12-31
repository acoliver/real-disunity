use super::*;
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// Long enough for a loaded machine. No passing test waits this long.
const WAIT: Duration = Duration::from_secs(30);

struct DropId(mpsc::Sender<std::thread::ThreadId>);
impl Drop for DropId {
    fn drop(&mut self) {
        let _ = self.0.send(std::thread::current().id());
    }
}

fn wait_ticket<T>(mut ticket: Ticket<T>) -> Outcome<T> {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match ticket.try_take() {
            Ok(result) => return result,
            Err(pending) => {
                ticket = pending;
                assert!(std::time::Instant::now() < deadline, "ticket timed out");
                std::thread::yield_now();
            }
        }
    }
}
fn ready_ticket<T>(result: Outcome<T>) -> Ticket<T> {
    let cell = Arc::new(crate::ticket::Cell::new());
    cell.finish(result);
    Ticket::new(cell, None)
}

#[test]
fn frames_return_ordered_values_on_workers_and_propagate_panics() {
    let jobs = JobSystem::new(3);
    let caller = std::thread::current().id();
    assert!(!on_worker_thread());
    let rows = jobs.run_indexed(12, 3, |_| (std::thread::current().id(), on_worker_thread()));
    assert!(rows.iter().all(|(id, marked)| *id != caller && *marked));
    assert!(!on_worker_thread());
    for workers in [1, 2, 3, 8] {
        let jobs = JobSystem::new(workers);
        for streams in [0, 1, 2, 3, 8, 50] {
            for count in [0, 1, 2, 7, 100] {
                assert_eq!(
                    jobs.run_indexed(count, streams, |i| i),
                    (0..count).collect::<Vec<_>>()
                );
            }
        }
    }
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        jobs.run_indexed(5, 2, |i| {
            assert!(i != 2, "frame failure");
            i
        })
    }));
    let panic = panic.unwrap_err();
    let text = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied());
    assert_eq!(text, Some("frame failure"));
    assert_eq!(jobs.run_indexed(3, 1, |i| i), vec![0, 1, 2]);
}

#[test]
fn background_jobs_leave_a_worker_available_for_frames() {
    let jobs = JobSystem::new(2);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = jobs.background(move || {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(WAIT).unwrap();
        4
    });
    entered_rx.recv_timeout(WAIT).unwrap();
    let queued = jobs.background(|| 5);
    assert_eq!(jobs.run_indexed(5, 2, |i| i), vec![0, 1, 2, 3, 4]);
    release_tx.send(()).unwrap();
    assert_eq!(wait_ticket(running), Ok(4));
    assert_eq!(wait_ticket(queued), Ok(5));
}

#[test]
fn background_panic_is_a_ticket_error_and_pool_continues() {
    let jobs = JobSystem::new(2);
    assert_eq!(
        wait_ticket(jobs.background(|| -> usize { panic!("background failure") })),
        Err(JobError::Panicked("background failure".into()))
    );
    assert_eq!(wait_ticket(jobs.background(|| 7)), Ok(7));
}

#[test]
fn try_take_returns_unfinished_ticket_and_cancel_finishes_queued_ticket() {
    let jobs = JobSystem::new(1);
    let (release_tx, release_rx) = mpsc::channel();
    let running = jobs.background(move || release_rx.recv_timeout(WAIT).unwrap());
    let (ran_tx, ran_rx) = mpsc::channel();
    let queued = jobs.background(move || {
        ran_tx.send(()).unwrap();
        2
    });
    let queued = queued.try_take().unwrap_err();
    assert!(queued.cancel());
    assert_eq!(wait_ticket(queued), Err(JobError::Cancelled));
    release_tx.send(()).unwrap();
    assert_eq!(wait_ticket(running), Ok(()));
    assert!(ran_rx.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn cancellation_releases_bounded_handle_capacity_immediately() {
    let jobs = JobSystem::new(1);
    let handle = jobs.background_bounded(1);
    let (release_tx, release_rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    let running = jobs.background(move || {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(WAIT).unwrap();
    });
    started_rx.recv_timeout(WAIT).unwrap();
    let queued = handle.submit(7, |value| value).unwrap();
    assert!(queued.cancel());
    assert_eq!(wait_ticket(queued), Err(JobError::Cancelled));
    let accepted = handle
        .submit(8, |value| value)
        .expect("cancel frees capacity");
    release_tx.send(()).unwrap();
    assert_eq!(wait_ticket(running), Ok(()));
    assert_eq!(wait_ticket(accepted), Ok(8));
}

#[test]
fn bounded_handles_are_independent_and_move_accepted_values_to_workers() {
    let jobs = JobSystem::new(1);
    let first = jobs.background_bounded(1);
    let second = jobs.background_bounded(1);
    let (release_tx, release_rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    let blocker = jobs.background(move || {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(WAIT).unwrap();
    });
    started_rx.recv_timeout(WAIT).unwrap();
    let caller = std::thread::current().id();
    let (drop1_tx, drop1_rx) = mpsc::channel();
    let Ok(accepted) = first.submit(DropId(drop1_tx), |value| {
        drop(value);
        1
    }) else {
        panic!("admitted");
    };
    let (drop2_tx, drop2_rx) = mpsc::channel();
    let Ok(other) = second.submit(DropId(drop2_tx), |value| {
        drop(value);
        2
    }) else {
        panic!("independent handle");
    };
    let (return_tx, return_rx) = mpsc::channel();
    let Err(refused) = first.submit(DropId(return_tx), |value| {
        drop(value);
        3
    }) else {
        panic!("full handle admitted");
    };
    drop(refused);
    assert_eq!(return_rx.recv_timeout(WAIT).unwrap(), caller);
    release_tx.send(()).unwrap();
    assert_eq!(wait_ticket(blocker), Ok(()));
    assert_eq!(wait_ticket(accepted), Ok(1));
    assert_eq!(wait_ticket(other), Ok(2));
    assert_ne!(drop1_rx.recv_timeout(WAIT).unwrap(), caller);
    assert_ne!(drop2_rx.recv_timeout(WAIT).unwrap(), caller);
}

#[test]
fn cancelled_queued_io_ticket_finishes_while_both_io_workers_are_held() {
    let jobs = JobSystem::new(1);
    let mut releases = Vec::new();
    let mut entered = Vec::new();
    for _ in 0..2 {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        entered.push(started_rx);
        releases.push(release_tx);
        let _ticket = jobs.io(move || {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(WAIT).unwrap();
        });
    }
    for rx in entered {
        rx.recv_timeout(WAIT).unwrap();
    }
    let (ran_tx, ran_rx) = mpsc::channel();
    let queued = jobs.io(move || ran_tx.send(()).unwrap());
    assert!(queued.cancel());
    assert_eq!(wait_ticket(queued), Err(JobError::Cancelled));
    for tx in releases {
        tx.send(()).unwrap();
    }
    assert!(ran_rx.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn io_workers_do_not_delay_cpu_or_frame_work() {
    let jobs = JobSystem::new(2);
    let mut releases = Vec::new();
    let mut entered = Vec::new();
    let mut io = Vec::new();
    for _ in 0..2 {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        releases.push(release_tx);
        entered.push(started_rx);
        io.push(jobs.io(move || {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(WAIT).unwrap();
            1
        }));
    }
    for rx in entered {
        rx.recv_timeout(WAIT).unwrap();
    }
    assert_eq!(wait_ticket(jobs.background(|| 8)), Ok(8));
    assert_eq!(jobs.run_indexed(3, 2, |i| i), vec![0, 1, 2]);
    for tx in releases {
        tx.send(()).unwrap();
    }
    assert_eq!(
        io.into_iter().map(wait_ticket).collect::<Vec<_>>(),
        vec![Ok(1), Ok(1)]
    );
}

#[test]
fn nested_run_indexed_inside_background_and_io_jobs_completes() {
    let jobs = JobSystem::new(1);
    assert_eq!(
        wait_ticket(jobs.background({
            let nested = jobs.clone();
            move || nested.run_indexed(3, 2, |i| i + 1)
        })),
        Ok(vec![1, 2, 3])
    );
    assert_eq!(
        wait_ticket(jobs.io({
            let nested = jobs.clone();
            move || nested.run_indexed(2, 2, |i| i + 4)
        })),
        Ok(vec![4, 5])
    );
}

#[test]
fn background_work_continues_after_frame_panic() {
    let jobs = JobSystem::new(2);
    let (ran_tx, ran_rx) = mpsc::channel();
    let background = jobs.background(move || ran_tx.send(()).unwrap());
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        jobs.run_indexed(1, 1, |_| panic!("frame"))
    }));
    ran_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(wait_ticket(background), Ok(()));
}

#[test]
fn fixed_completions_hold_finished_results_until_due_and_wait_for_due_results() {
    let jobs = JobSystem::new(2);
    let completed = jobs.background(|| 20);
    let completed = wait_ticket(completed);
    let mut fixed = Completions::fixed(2);
    let ticket = ready_ticket(completed);
    fixed.push_at(4, ticket);
    assert!(fixed.collect_at(5).is_empty());
    assert_eq!(fixed.collect_at(6), vec![Ok(20)]);

    let (release_tx, release_rx) = mpsc::channel();
    let (entered_tx, entered_rx) = mpsc::channel();
    let delayed = jobs.background(move || {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(WAIT).unwrap();
        30
    });
    entered_rx.recv_timeout(WAIT).unwrap();
    let mut due = Completions::fixed(0);
    due.push_at(7, delayed);
    let (collect_tx, collect_rx) = mpsc::channel();
    let collector = std::thread::spawn(move || collect_tx.send(due.collect_at(7)).unwrap());
    assert!(collect_rx.recv_timeout(Duration::from_millis(50)).is_err());
    release_tx.send(()).unwrap();
    assert_eq!(collect_rx.recv_timeout(WAIT).unwrap(), vec![Ok(30)]);
    collector.join().unwrap();
}

#[test]
fn process_shared_pool_is_stable_and_runs_work() {
    let first = JobSystem::shared();
    let second = JobSystem::shared();
    assert!(std::ptr::eq(first, second));
    assert_eq!(first.run_indexed(4, 2, |index| index + 5), vec![5, 6, 7, 8]);
}

#[test]
fn machine_sizes_and_thread_count_are_available() {
    assert_eq!([16, 4, 3, 2, 1, 0].map(workers_for), [14, 2, 1, 1, 1, 1]);
    let jobs = JobSystem::new(4);
    assert_eq!(jobs.threads(), 4);
}

#[test]
fn every_index_runs_once_in_each_of_two_hundred_batches() {
    let jobs = JobSystem::new(4);
    let counts = Arc::new(
        (0..64)
            .map(|_| std::sync::atomic::AtomicUsize::new(0))
            .collect::<Vec<_>>(),
    );
    for _ in 0..200 {
        let counts = Arc::clone(&counts);
        assert_eq!(
            jobs.run_indexed(64, 4, move |i| {
                counts[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                i
            })
            .len(),
            64
        );
    }
    assert!(
        counts
            .iter()
            .all(|count| count.load(std::sync::atomic::Ordering::Relaxed) == 200)
    );
}

#[test]
#[should_panic(expected = "a job system has at least one worker")]
fn a_pool_of_zero_workers_is_refused() {
    let _ = JobSystem::new(0);
}

const SHORT: Duration = Duration::from_millis(150);

/// A job body that reports its start and then waits for its release.
fn held(started: mpsc::Sender<()>, release: mpsc::Receiver<()>) -> impl FnOnce() + Send + 'static {
    move || {
        started.send(()).unwrap();
        release.recv_timeout(WAIT).unwrap();
    }
}

#[test]
fn a_frame_batch_finishes_while_queued_background_work_stays_blocked() {
    // Either worker may hold the stream that waits for the other, so try both release orders.
    for first in [0, 1] {
        let jobs = JobSystem::new(2);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (releases, holds): (Vec<_>, Vec<_>) = (0..2)
            .map(|_| {
                let (release_tx, release_rx) = mpsc::channel::<()>();
                (release_tx, std::sync::Mutex::new(release_rx))
            })
            .unzip();
        let (batch_tx, batch_rx) = mpsc::channel();
        let batch_jobs = jobs.clone();
        let batch = std::thread::spawn(move || {
            let values = batch_jobs.run_indexed(2, 2, |index| {
                entered_tx.send(()).unwrap();
                holds[index].lock().unwrap().recv_timeout(WAIT).unwrap();
                index
            });
            batch_tx.send(values).unwrap();
        });
        entered_rx.recv_timeout(WAIT).unwrap();
        entered_rx.recv_timeout(WAIT).unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let background = jobs.background(held(started_tx, release_rx));
        releases[first].send(()).unwrap();
        // The worker freed by the first stream now holds the background job.
        started_rx.recv_timeout(WAIT).unwrap();
        releases[1 - first].send(()).unwrap();
        assert_eq!(
            batch_rx.recv_timeout(WAIT / 2),
            Ok(vec![0, 1]),
            "the batch waited for the background job, stream {first} released first"
        );
        batch.join().unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(wait_ticket(background), Ok(()));
    }
}

#[test]
fn dropping_the_system_cancels_queued_work_and_waits_for_running_work_in_both_lanes() {
    let jobs = JobSystem::new(2);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_cpu_tx, release_cpu_rx) = mpsc::channel();
    let cpu = jobs.background(held(started_tx.clone(), release_cpu_rx));
    let mut io = Vec::new();
    let mut release_io = Vec::new();
    for _ in 0..2 {
        let (release_tx, release_rx) = mpsc::channel();
        io.push(jobs.io(held(started_tx.clone(), release_rx)));
        release_io.push(release_tx);
    }
    for _ in 0..3 {
        started_rx.recv_timeout(WAIT).unwrap();
    }
    let (ran_tx, ran_rx) = mpsc::channel();
    let ran_io_tx = ran_tx.clone();
    let queued_cpu = jobs.background(move || ran_tx.send("cpu").unwrap());
    let queued_io = jobs.io(move || ran_io_tx.send("io").unwrap());

    let (dropped_tx, dropped_rx) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(jobs);
        dropped_tx.send(()).unwrap();
    });
    // Queued work is cancelled while the running jobs are still held.
    assert_eq!(wait_ticket(queued_cpu), Err(JobError::Cancelled));
    assert_eq!(wait_ticket(queued_io), Err(JobError::Cancelled));
    release_cpu_tx.send(()).unwrap();
    assert_eq!(wait_ticket(cpu), Ok(()));
    assert!(
        dropped_rx.recv_timeout(SHORT).is_err(),
        "drop returned while io jobs were running"
    );
    for release in release_io {
        release.send(()).unwrap();
    }
    dropped_rx.recv_timeout(WAIT).unwrap();
    dropper.join().unwrap();
    for ticket in io {
        assert_eq!(wait_ticket(ticket), Ok(()));
    }
    assert!(ran_rx.try_recv().is_err(), "a cancelled job ran");
}

#[test]
fn a_worker_can_drop_the_last_system_handle_without_waiting_for_itself() {
    for (workers, on_io) in [(1, false), (3, false), (1, true)] {
        let jobs = JobSystem::new(workers);
        let last = jobs.clone();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel();
        let body = move || {
            go_rx.recv_timeout(WAIT).unwrap();
            drop(last);
            done_tx.send(()).unwrap();
        };
        let ticket = if on_io {
            jobs.io(body)
        } else {
            jobs.background(body)
        };
        drop(jobs);
        // Only now does the job hold the last handle.
        go_tx.send(()).unwrap();
        assert_eq!(
            done_rx.recv_timeout(WAIT),
            Ok(()),
            "workers {workers}, io lane: {on_io}"
        );
        assert_eq!(wait_ticket(ticket), Ok(()));
    }
}

#[test]
fn a_worker_that_drops_the_last_handle_waits_for_the_other_running_jobs_of_both_lanes() {
    for (dropper_on_io, running_on_io) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let jobs = JobSystem::new(3);
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let body = held(started_tx, release_rx);
        let running = if running_on_io {
            jobs.io(body)
        } else {
            jobs.background(body)
        };
        started_rx.recv_timeout(WAIT).unwrap();
        let last = jobs.clone();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let body = move || {
            go_rx.recv_timeout(WAIT).unwrap();
            drop(last);
            dropped_tx.send(()).unwrap();
        };
        let dropper = if dropper_on_io {
            jobs.io(body)
        } else {
            jobs.background(body)
        };
        drop(jobs);
        go_tx.send(()).unwrap();
        let case = format!("dropper on io: {dropper_on_io}, running on io: {running_on_io}");
        assert!(
            dropped_rx.recv_timeout(SHORT).is_err(),
            "drop did not wait, {case}"
        );
        release_tx.send(()).unwrap();
        assert_eq!(dropped_rx.recv_timeout(WAIT), Ok(()), "{case}");
        assert_eq!(wait_ticket(running), Ok(()));
        assert_eq!(wait_ticket(dropper), Ok(()));
    }
}

#[test]
fn a_worker_of_another_system_waits_for_running_work_when_it_drops_the_last_handle() {
    let outer = JobSystem::new(1);
    let inner = JobSystem::new(1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = inner.background(held(started_tx, release_rx));
    started_rx.recv_timeout(WAIT).unwrap();
    let (dropped_tx, dropped_rx) = mpsc::channel();
    let dropper = outer.background(move || {
        drop(inner);
        dropped_tx.send(()).unwrap();
    });
    assert!(
        dropped_rx.recv_timeout(SHORT).is_err(),
        "drop returned while a job was running"
    );
    release_tx.send(()).unwrap();
    dropped_rx.recv_timeout(WAIT).unwrap();
    assert_eq!(wait_ticket(running), Ok(()));
    assert_eq!(wait_ticket(dropper), Ok(()));
}

#[test]
fn ready_completions_hold_a_finished_result_behind_an_unfinished_one() {
    let jobs = JobSystem::new(2);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let first = jobs.background(move || {
        release_rx.recv_timeout(WAIT).unwrap();
        10
    });
    let mut sink = Completions::when_ready();
    sink.push(first);
    sink.push(ready_ticket(Ok(20)));
    assert!(sink.collect().is_empty());
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    let delivered = loop {
        let results = sink.collect();
        if !results.is_empty() {
            break results;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no completion arrived"
        );
        std::thread::yield_now();
    };
    // The second result was ready all along, so both arrive in one collect.
    assert_eq!(delivered, vec![Ok(10), Ok(20)]);
}

#[test]
fn jobs_that_finish_in_reverse_are_delivered_in_submission_order() {
    let jobs = JobSystem::new(4);
    let mut sink = Completions::fixed(0);
    let mut controls = Vec::new();
    for value in 0..3 {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let body = held(started_tx, release_rx);
        sink.push_at(
            0,
            jobs.background(move || {
                body();
                done_tx.send(()).unwrap();
                value
            }),
        );
        started_rx.recv_timeout(WAIT).unwrap();
        controls.push((release_tx, done_rx));
    }
    for (release, done) in controls.into_iter().rev() {
        release.send(()).unwrap();
        done.recv_timeout(WAIT).unwrap();
    }
    let (collected_tx, collected_rx) = mpsc::channel();
    let collector = std::thread::spawn(move || collected_tx.send(sink.collect_at(0)).unwrap());
    assert_eq!(
        collected_rx.recv_timeout(WAIT).unwrap(),
        vec![Ok(0), Ok(1), Ok(2)]
    );
    collector.join().unwrap();
}

#[test]
fn a_nested_batch_on_another_system_runs_no_other_job_of_the_callers_pool() {
    let outer = JobSystem::new(1);
    let inner = JobSystem::new(1);
    let (started_tx, started_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (frame_ran_tx, frame_ran_rx) = mpsc::channel::<()>();
    let frame_ran_rx = std::sync::Mutex::new(frame_ran_rx);
    let nested = outer.background(move || {
        started_tx.send(()).unwrap();
        go_rx.recv_timeout(WAIT).unwrap();
        // While this batch runs, a frame stream waits for the outer worker.
        inner.run_indexed(1, 1, |_| {
            frame_ran_rx.lock().unwrap().recv_timeout(SHORT).is_err()
        })
    });
    started_rx.recv_timeout(WAIT).unwrap();
    let frame_jobs = outer.clone();
    let (frame_tx, frame_rx) = mpsc::channel();
    let frame = std::thread::spawn(move || {
        go_tx.send(()).unwrap();
        let values = frame_jobs.run_indexed(1, 1, |_| {
            let _ = frame_ran_tx.send(());
            7
        });
        frame_tx.send(values).unwrap();
    });
    assert_eq!(
        wait_ticket(nested),
        Ok(vec![true]),
        "the outer worker ran a frame job inside the nested batch"
    );
    assert_eq!(frame_rx.recv_timeout(WAIT).unwrap(), vec![7]);
    frame.join().unwrap();
}

#[test]
fn a_cancelled_bounded_job_frees_its_place_exactly_once() {
    let jobs = JobSystem::new(1);
    let handle = jobs.background_bounded(1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_first_tx, release_first_rx) = mpsc::channel();
    let first = jobs.background(held(started_tx.clone(), release_first_rx));
    started_rx.recv_timeout(WAIT).unwrap();
    let cancelled = handle.submit(1, |value| value).unwrap();
    // Queued between the cancelled job and the next bounded one, so the worker
    // passes the cancelled entry and then stops here.
    let (release_second_tx, release_second_rx) = mpsc::channel();
    let second = jobs.background(held(started_tx, release_second_rx));
    assert!(cancelled.cancel());
    let waiting = handle.submit(2, |value| value).unwrap();
    release_first_tx.send(()).unwrap();
    started_rx.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(handle.submit(3, |value| value), Err(3)),
        "a second job was admitted while one was waiting"
    );
    release_second_tx.send(()).unwrap();
    assert_eq!(wait_ticket(first), Ok(()));
    assert_eq!(wait_ticket(second), Ok(()));
    assert_eq!(wait_ticket(waiting), Ok(2));
}

#[test]
fn one_worker_runs_a_waiting_frame_before_earlier_queued_background_work() {
    one_worker_frame_runs_first(1);
}

#[test]
fn one_worker_runs_a_waiting_frame_of_two_streams_before_queued_background_work() {
    one_worker_frame_runs_first(2);
}

fn one_worker_frame_runs_first(streams: usize) {
    let jobs = JobSystem::new(1);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = jobs.background(held(started_tx, release_rx));
    started_rx.recv_timeout(WAIT).unwrap();
    let (order_tx, order_rx) = mpsc::channel();
    let frame_order_tx = order_tx.clone();
    let queued = jobs.background(move || order_tx.send("background").unwrap());
    let frame_jobs = jobs.clone();
    let frame = std::thread::spawn(move || {
        frame_jobs.run_indexed(streams, streams, |_| frame_order_tx.send("frame").unwrap());
    });
    // Reads the lane only to know that the batch is waiting before the release.
    let deadline = std::time::Instant::now() + WAIT;
    while jobs.inner.cpu.waiting_frames() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the batch never waited"
        );
        std::thread::yield_now();
    }
    release_tx.send(()).unwrap();
    for _ in 0..streams {
        assert_eq!(order_rx.recv_timeout(WAIT), Ok("frame"));
    }
    assert_eq!(order_rx.recv_timeout(WAIT), Ok("background"));
    frame.join().unwrap();
    assert_eq!(wait_ticket(running), Ok(()));
    assert_eq!(wait_ticket(queued), Ok(()));
}

#[test]
fn two_hundred_batches_use_no_more_than_the_pools_four_threads() {
    let jobs = JobSystem::new(4);
    let mut threads = std::collections::HashSet::new();
    for _ in 0..200 {
        threads.extend(jobs.run_indexed(8, 4, |_| std::thread::current().id()));
    }
    assert!(threads.len() <= 4, "{} threads ran jobs", threads.len());
}

#[cfg(not(target_vendor = "apple"))]
#[test]
fn every_worker_thread_ends_after_the_last_handle_is_dropped() {
    struct Ended(mpsc::Sender<std::thread::ThreadId>, std::thread::ThreadId);
    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.send(self.1);
        }
    }
    thread_local! {
        static ENDED: std::cell::RefCell<Option<Ended>> = const { std::cell::RefCell::new(None) };
    }
    fn watch(ended: &mpsc::Sender<std::thread::ThreadId>) -> std::thread::ThreadId {
        let id = std::thread::current().id();
        ENDED.with(|slot| *slot.borrow_mut() = Some(Ended(ended.clone(), id)));
        id
    }

    let jobs = JobSystem::new(3);
    let (ended_tx, ended_rx) = mpsc::channel();
    // Each job waits until all jobs of its lane have started, so each runs on its own thread.
    let all_started = |started: &std::sync::atomic::AtomicUsize, count: usize| {
        started.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let deadline = std::time::Instant::now() + WAIT;
        while started.load(std::sync::atomic::Ordering::Acquire) < count {
            assert!(
                std::time::Instant::now() < deadline,
                "a worker did not start"
            );
            std::thread::yield_now();
        }
    };
    let cpu_started = std::sync::atomic::AtomicUsize::new(0);
    let mut watched = jobs.run_indexed(3, 3, |_| {
        all_started(&cpu_started, 3);
        watch(&ended_tx)
    });
    let io_started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let io: Vec<_> = (0..2)
        .map(|_| {
            let (started, ended) = (Arc::clone(&io_started), ended_tx.clone());
            jobs.io(move || {
                all_started(&started, 2);
                watch(&ended)
            })
        })
        .collect();
    watched.extend(io.into_iter().map(|ticket| wait_ticket(ticket).unwrap()));

    drop(jobs);
    let mut ended: Vec<_> = (0..5)
        .map(|_| {
            ended_rx
                .recv_timeout(WAIT)
                .expect("a worker thread did not end")
        })
        .collect();
    ended.sort_unstable_by_key(|id| format!("{id:?}"));
    watched.sort_unstable_by_key(|id| format!("{id:?}"));
    assert_eq!(ended, watched);
}

/// The name the operating system shows for the current thread. A thread that libdispatch started
/// has no name in `std::thread::current()`.
#[cfg(target_vendor = "apple")]
fn current_name() -> Option<String> {
    objc2_foundation::NSThread::currentThread()
        .name()
        .map(|name| name.to_string())
}

#[cfg(not(target_vendor = "apple"))]
fn current_name() -> Option<String> {
    std::thread::current().name().map(str::to_owned)
}

#[test]
fn frame_jobs_run_on_named_pool_threads_and_never_on_the_caller() {
    let jobs = JobSystem::new(3);
    let caller = std::thread::current().id();
    for streams in [1, 3] {
        for (id, name) in jobs.run_indexed(40, streams, |_| {
            (std::thread::current().id(), current_name())
        }) {
            assert_ne!(id, caller, "{streams} streams");
            let name = name.expect("a named pool thread");
            assert!(name.starts_with("render task "), "{name}");
        }
    }
}

/// CPU contention must not schedule a frame's parallel work behind other processes.
#[cfg(target_vendor = "apple")]
#[test]
fn every_cpu_worker_runs_at_user_interactive_qos() {
    use objc2_foundation::{NSQualityOfService, NSThread};
    let jobs = JobSystem::new(3);
    let started = std::sync::atomic::AtomicUsize::new(0);
    // Each job waits until all three run at once, so the three are the pool's three threads.
    let seen = jobs.run_indexed(3, 3, |_| {
        started.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let deadline = std::time::Instant::now() + WAIT;
        while started.load(std::sync::atomic::Ordering::Acquire) < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "a worker did not start"
            );
            std::thread::yield_now();
        }
        (NSThread::currentThread().qualityOfService(), current_name())
    });
    let mut names = Vec::new();
    for (quality, name) in seen {
        assert_eq!(quality, NSQualityOfService::UserInteractive);
        names.push(name.expect("a named pool thread"));
    }
    names.sort();
    assert_eq!(names, ["render task 0", "render task 1", "render task 2"]);
}

#[test]
fn background_work_leaves_one_of_several_workers_free() {
    let limits = [1, 2, 5].map(|workers| JobSystem::new(workers).background_threads());
    assert_eq!(limits, [1, 1, 4]);
}
