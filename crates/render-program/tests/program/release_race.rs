use std::sync::Barrier;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use worldrunner_render_gpu::submission::SubmitError;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{BufferHandle, ProgramRuntime};

use crate::common::Gpu;

const ITERATIONS: usize = 20_000;

fn release_buffer_until_done(runtime: &mut ProgramRuntime, handle: BufferHandle) {
    loop {
        match runtime.release_buffer(handle) {
            Ok(_) => return,
            Err(ProgramError::Busy(_)) => std::hint::spin_loop(),
            Err(error) => panic!("buffer release failed: {error}"),
        }
    }
}

#[test]
fn releasing_buffers_does_not_make_begin_busy() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let handle = runtime.create_buffer("release race", &[0; 16]).unwrap();
    let authority = gpu.authority.clone();
    let device = gpu.device.clone();
    let start = std::sync::Arc::new(Barrier::new(2));
    let failures = std::sync::Arc::new(AtomicUsize::new(0));

    std::thread::scope(|scope| {
        let release_start = start.clone();
        scope.spawn(move || {
            release_start.wait();
            for _ in 0..ITERATIONS {
                release_buffer_until_done(&mut runtime, handle);
            }
        });
        let begin_start = start.clone();
        let begin_failures = failures.clone();
        scope.spawn(move || {
            begin_start.wait();
            for _ in 0..ITERATIONS {
                match authority.begin(&device) {
                    Ok(frame) => drop(frame),
                    Err(SubmitError::Busy(_)) => {
                        begin_failures.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => panic!("frame begin failed: {error}"),
                }
            }
        });
    });

    let failures = failures.load(Ordering::Relaxed);
    assert_eq!(
        failures, 0,
        "begin observed Busy {failures} times during buffer releases"
    );
}

#[test]
fn releasing_buffers_does_not_make_replacement_busy() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let handle = runtime.create_buffer("replacement race", &[0; 16]).unwrap();
    let authority = gpu.authority.clone();
    let start = std::sync::Arc::new(Barrier::new(2));
    let failures = std::sync::Arc::new(AtomicUsize::new(0));

    std::thread::scope(|scope| {
        let release_start = start.clone();
        scope.spawn(move || {
            release_start.wait();
            for _ in 0..ITERATIONS {
                release_buffer_until_done(&mut runtime, handle);
            }
        });
        let replacement_start = start.clone();
        let replacement_failures = failures.clone();
        scope.spawn(move || {
            replacement_start.wait();
            for _ in 0..ITERATIONS {
                match authority.try_replacement() {
                    Ok(guard) => drop(guard),
                    Err(SubmitError::Busy(_)) => {
                        replacement_failures.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => panic!("replacement failed: {error}"),
                }
            }
        });
    });

    let failures = failures.load(Ordering::Relaxed);
    assert_eq!(
        failures, 0,
        "try_replacement observed Busy {failures} times during buffer releases"
    );
}

#[test]
fn begin_waits_for_release_closure_and_then_succeeds() {
    let gpu = Gpu::new();
    let authority = gpu.authority.clone();
    let device = gpu.device.clone();
    let (start, start_rx) = std::sync::mpsc::sync_channel(0);
    let (attempted, attempted_rx) = std::sync::mpsc::sync_channel(0);

    std::thread::scope(|scope| {
        let begin = scope.spawn(move || {
            start_rx.recv().unwrap();
            attempted.send(()).unwrap();
            authority.begin(&device).map(drop)
        });
        let result = gpu.authority.with_release(|_| {
            start.send(()).unwrap();
            attempted_rx
                .recv()
                .expect("begin thread started during release");
        });
        result.expect("release closure succeeds");
        begin.join().unwrap().expect("begin succeeds after release");
    });
}
