use super::*;

#[test]
fn gpu_public_split_capture_completes_the_first_blended_reflection_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut frame = Frame::from_scene(&fixture::blended_reflection_scene());
    assert!(frame.gpu.uses_stock_mesh_alpha());
    assert_eq!(frame.gpu.statistics().passes, PassDrawStatistics::default());
    let seen = Rc::new(RefCell::new(Seen::default()));
    let mut sampler = frame.sampler(&seen);

    frame.settle();
    let (suffix, observer) = frame.capture_composed(&view(0), &mut sampler);
    assert_eq!(suffix, Ok(()));
    assert_eq!(observer.outcome(), Some(CaptureOutcome::Complete));
    frame.settle();
}
