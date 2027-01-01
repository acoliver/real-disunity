use crate::DisunityResult;
use crate::jobs::{disunity_job_submit, disunity_job_workers};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

static SENDER: Mutex<Option<mpsc::Sender<(u32, bool)>>> = Mutex::new(None);

unsafe extern "C" fn report(worker: u32) {
    let sender = SENDER.lock().unwrap().take().unwrap();
    sender
        .send((worker, worldrunner_jobs::on_worker_thread()))
        .unwrap();
}

#[test]
fn a_submitted_callback_runs_on_a_pool_worker_with_its_index() {
    let (sender, receiver) = mpsc::channel();
    *SENDER.lock().unwrap() = Some(sender);
    // SAFETY: `report` is a plain function and does not unwind once a sender is set.
    assert_eq!(
        unsafe { disunity_job_submit(Some(report), 7) }.code,
        DisunityResult::ok().code
    );
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(10)),
        Ok((7, true))
    );
}

#[test]
fn null_arguments_are_refused() {
    let refused = DisunityResult::invalid_argument().code;
    // SAFETY: both calls check for null before using the pointer.
    unsafe {
        assert_eq!(disunity_job_submit(None, 1).code, refused);
        assert_eq!(disunity_job_workers(std::ptr::null_mut()).code, refused);
    }
}
