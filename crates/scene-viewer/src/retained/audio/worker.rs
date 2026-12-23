use super::{
    State,
    ring::{BLOCK, Ring},
};
use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    thread::{self, JoinHandle},
    time::Duration,
};

/// The worker's step, shared with tests that drive it without a thread.
pub(super) fn render_block(state: &mut State, ring: &Ring, output: &mut [[f32; 2]; BLOCK]) {
    state.render(ring.written(), output);
    ring.push(output);
}

pub(super) fn start(state: Arc<Mutex<State>>, ring: Arc<Ring>) -> std::io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("short-clip-mixer".into())
        .spawn(move || {
            let mut output = [[0.0; 2]; BLOCK];
            while ring.running.load(Ordering::Acquire) {
                if ring.free() >= BLOCK {
                    let mut state = state.lock().expect("audio mixer poisoned");
                    render_block(&mut state, &ring, &mut output);
                } else {
                    thread::sleep(Duration::from_millis(2));
                }
            }
        })
}
