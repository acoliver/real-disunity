use super::{Queued, RenderThread};
use crate::ViewerError;
use std::rc::Rc;

/// State that is not `Send`, built on the thread.
struct Local(Rc<u64>);

fn counting() -> RenderThread<u64, u64> {
    RenderThread::spawn(
        || Ok(Local(Rc::new(100))),
        |state: &mut Local, packet: u64| *state.0 + packet,
    )
    .unwrap()
}

#[test]
fn state_is_built_on_the_thread_and_frames_come_back_in_order() {
    let mut thread = counting();
    for packet in 0..3 {
        while matches!(thread.send(packet).unwrap(), Queued::Full(_)) {
            thread.drain().unwrap();
        }
    }
    thread.drain().unwrap();
    assert_eq!(thread.results().unwrap(), vec![100, 101, 102]);
    thread.shutdown().unwrap();
}

#[test]
fn a_build_error_is_returned_from_spawn() {
    let result = RenderThread::<u64, u64>::spawn(
        || Err::<Local, _>(ViewerError::Driver("no device".into())),
        |_: &mut Local, packet| packet,
    );
    assert!(matches!(result, Err(ViewerError::Driver(message)) if message == "no device"));
}

#[test]
fn a_panic_surfaces_on_the_next_call() {
    let mut thread = RenderThread::<u64, u64>::spawn(
        || Ok(()),
        |(): &mut (), packet| {
            assert!(packet != 1, "boom");
            packet
        },
    )
    .unwrap();
    let _ = thread.send(1).unwrap();
    let error = loop {
        match thread.results() {
            Err(error) => break error,
            Ok(_) => std::thread::yield_now(),
        }
    };
    assert!(matches!(error, ViewerError::Driver(message) if message.contains("render thread")));
}
