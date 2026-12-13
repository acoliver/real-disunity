use super::*;
use std::collections::HashSet;
use std::sync::Mutex;

/// The name the operating system and profilers show for the current thread. A thread that
/// libdispatch started has no name in `std::thread::current()`.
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
fn a_machine_keeps_two_threads_for_the_main_thread_and_the_lane() {
    assert_eq!(machine_threads(16), 14);
    assert_eq!(machine_threads(4), 2);
    assert_eq!(machine_threads(3), 1);
    assert_eq!(machine_threads(2), 1);
    assert_eq!(machine_threads(1), 1);
    assert_eq!(machine_threads(0), 1);
}

#[test]
fn a_pool_has_the_threads_it_was_built_with() {
    for threads in [1, 2, 5] {
        assert_eq!(RenderTasks::new(threads).threads(), threads);
    }
}

#[test]
#[should_panic(expected = "at least one thread")]
fn a_pool_of_no_threads_is_refused() {
    let _ = RenderTasks::new(0);
}

#[test]
fn results_come_back_in_job_order_on_any_pool_and_stream_count() {
    for threads in [1, 2, 3, 8] {
        let tasks = RenderTasks::new(threads);
        for streams in [0, 1, 2, 3, 8, 50] {
            for count in [0, 1, 2, 7, 100] {
                let results = tasks.run_indexed(count, streams, |index| index * index);
                assert_eq!(
                    results,
                    (0..count).map(|index| index * index).collect::<Vec<_>>(),
                    "{threads} threads, {streams} streams, {count} jobs"
                );
            }
        }
    }
}

#[test]
fn every_job_runs_once_across_streams() {
    let tasks = RenderTasks::new(4);
    let runs: Vec<AtomicUsize> = (0..64).map(|_| AtomicUsize::new(0)).collect();
    tasks.run_indexed(runs.len(), 4, |index| {
        runs[index].fetch_add(1, Ordering::Relaxed)
    });
    assert!(runs.iter().all(|runs| runs.load(Ordering::Relaxed) == 1));
}

/// The caller waits instead of taking jobs, so its own work can move off it.
#[test]
fn jobs_run_on_named_pool_threads_and_never_on_the_caller() {
    let tasks = RenderTasks::new(3);
    let caller = std::thread::current().id();
    for streams in [1, 3] {
        let seen = tasks.run_indexed(40, streams, |_| {
            (std::thread::current().id(), current_name())
        });
        for (id, name) in seen {
            assert_ne!(id, caller, "{streams} streams");
            let name = name.expect("a named pool thread");
            assert!(name.starts_with(THREAD_NAME), "{name}");
        }
    }
}

/// Threads start once, when the pool is built; running jobs, frame after frame, starts none.
#[test]
fn a_pool_starts_its_threads_once_and_never_again() {
    let tasks = RenderTasks::new(4);
    assert_eq!(tasks.threads_started(), 4);
    let threads = Mutex::new(HashSet::new());
    for frame in 0..200 {
        tasks.run_indexed(16, 4, |_| {
            threads.lock().unwrap().insert(std::thread::current().id());
        });
        assert_eq!(tasks.threads_started(), 4, "frame {frame}");
    }
    assert!(threads.into_inner().unwrap().len() <= 4);
}

#[test]
fn a_panicking_job_panics_the_caller_and_the_pool_keeps_working() {
    let tasks = RenderTasks::new(2);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tasks.run_indexed(8, 2, |index| {
            assert!(index != 5, "job five fails");
            index
        })
    }))
    .expect_err("the job's panic reaches the caller");
    let message = unwound
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| unwound.downcast_ref::<&str>().copied());
    assert_eq!(message, Some("job five fails"));
    assert_eq!(tasks.run_indexed(3, 2, |index| index), vec![0, 1, 2]);
}

/// Every pool thread runs in the main thread's user-interactive class, so CPU contention does
/// not schedule the frame's parallel work behind other processes.
#[cfg(target_vendor = "apple")]
#[test]
fn every_pool_thread_runs_at_user_interactive_qos() {
    use objc2_foundation::{NSQualityOfService, NSThread};
    use std::sync::Barrier;
    let tasks = RenderTasks::new(3);
    // The barrier holds each stream until all three run at once, so the three are the pool's
    // three threads.
    let together = Barrier::new(3);
    let seen = tasks.run_indexed(3, 3, |_| {
        together.wait();
        (
            std::thread::current().id(),
            NSThread::currentThread().qualityOfService(),
            current_name(),
        )
    });
    let ids: HashSet<_> = seen.iter().map(|(id, ..)| *id).collect();
    assert_eq!(ids.len(), 3);
    let mut names = Vec::new();
    for (_, quality, name) in seen {
        assert_eq!(quality, NSQualityOfService::UserInteractive);
        names.push(name.expect("a named pool thread"));
    }
    names.sort();
    assert_eq!(names, ["render task 0", "render task 1", "render task 2"]);
}

#[test]
fn a_render_task_thread_has_no_transaction_to_look_up() {
    let tasks = RenderTasks::new(2);
    assert!(!on_render_task());
    assert!(crate::submission::Publications::current().is_none());
    let looked_up = tasks.run_indexed(4, 2, |_| {
        let on_task = on_render_task();
        let lookup = std::panic::catch_unwind(crate::submission::Publications::current);
        (on_task, lookup.is_err())
    });
    assert_eq!(looked_up, vec![(true, true); 4]);
    // The caller keeps its own lookup after the pool has run.
    assert!(!on_render_task());
    assert!(crate::submission::Publications::current().is_none());
}
