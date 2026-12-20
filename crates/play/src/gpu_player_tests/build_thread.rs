use super::*;

/// The thread the player's last frame was built on.
fn built_on(gpu: &PlayerGpu) -> Option<std::thread::ThreadId> {
    gpu.host().built_on
}

#[test]
fn no_viewer_frame_is_built_on_the_calling_thread() {
    let _turn = fixture_turn();
    let (_shared, _authority, gpu, _data) = window_player([8, 4]);
    let mut host = started_screen_fixture(&gpu);
    gpu.frame_for_viewer(&mut host, None).unwrap().unwrap();
    let built = built_on(&gpu);
    assert!(built.is_some(), "the viewer frame was built");
    assert_ne!(built, Some(std::thread::current().id()));
}

#[test]
fn no_terminal_frame_is_built_on_the_calling_thread() {
    let _turn = fixture_turn();
    let (_shared, _authority, gpu, _data) = window_player([8, 4]);
    let mut host = started_screen_fixture(&gpu);
    gpu.frame_for_viewer_with_terminal(&mut host, None).unwrap();
    let built = built_on(&gpu);
    assert!(built.is_some(), "the terminal frame was built");
    assert_ne!(built, Some(std::thread::current().id()));
}

#[test]
fn dropping_the_player_joins_the_build_worker() {
    let _turn = fixture_turn();
    let (_shared, _authority, gpu, _data) = window_player([8, 4]);
    let host = Arc::downgrade(&gpu.offscreen);
    drop(gpu);
    assert!(
        host.upgrade().is_none(),
        "the build thread still holds the host after the player is gone"
    );
}

#[test]
fn a_pending_flush_is_send() {
    fn send<T: Send>() {}
    send::<crate::offscreen::PendingFlush>();
    send::<crate::offscreen::FlushOutcome>();
}
