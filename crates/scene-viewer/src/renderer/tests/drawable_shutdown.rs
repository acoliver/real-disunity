use super::*;
use crate::app::Content;
use crate::retained::session::Session;
use crate::{
    FirstPresentedDrawableFailure, FirstPresentedDrawableOutcome, RetainedDriver, RetainedEvent,
    RetainedHost, RetainedTick, RetainedUpdate,
};
use std::{cell::RefCell, rc::Rc};

struct DrawableEvents(Rc<RefCell<Vec<RetainedEvent>>>);

impl RetainedDriver for DrawableEvents {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        panic!("drawable lifecycle delivery must not advance the driver");
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.0.borrow_mut().push(event.clone());
        Ok(())
    }
}

fn start_native_readback(
    event_loop: &EventLoop<()>,
    window: &Arc<Window>,
) -> (Renderer, RetainedHost) {
    let scene = super::super::retained_tests::source();
    let mut renderer = pollster::block_on(Renderer::new(
        event_loop.owned_display_handle(),
        window.clone(),
        &scene,
        None,
        crate::tests::CLAMP,
        2.into(),
    ))
    .unwrap();
    let size = renderer.viewport.unwrap();
    let mut host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [size.width, size.height],
            ..crate::tests::options()
        },
    )
    .unwrap();
    assert!(!renderer.resident.depth_fitting_enabled());
    render_one_native_submission(&mut renderer, &mut host);
    assert!(renderer.first_drawable_capture.is_none());
    assert!(renderer.first_drawable_pending.is_none());
    renderer.drain().unwrap();
    host.apply(RetainedUpdate::Ui(crate::retained::opaque_overlay()))
        .unwrap();
    let generation = host.accepted_generation();
    host.request_first_presented_drawable(generation).unwrap();
    renderer.publish_retained(&mut host.render).unwrap();
    assert_eq!(host.ready_generation(), generation);
    render_one_native_submission(&mut renderer, &mut host);
    assert!(renderer.first_drawable_pending.is_some());
    assert!(host.render.first_drawable_events.is_empty());
    (renderer, host)
}

fn render_one_native_submission(renderer: &mut Renderer, host: &mut RetainedHost) {
    let serial = renderer.context.submission().submitted_serial();
    assert!(matches!(
        renderer.render_retained(host).unwrap(),
        Some(FrameOutput::Presented)
    ));
    assert_eq!(renderer.context.submission().submitted_serial(), serial + 1);
}

pub(super) fn shutdown_with_first_drawable_in_flight(
    event_loop: &EventLoop<()>,
    window: &Arc<Window>,
) {
    let (mut renderer, host) = start_native_readback(event_loop, window);
    let generation = host.accepted_generation();
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = Session::new(host, &mut driver);
    // The device is healthy. An unrelated renderer error must not turn into Mapping.
    let (send, errors) = std::sync::mpsc::channel();
    let original_errors = std::mem::replace(&mut renderer.errors, errors);
    let diagnostic = "injected uncaptured validation error";
    send.send(diagnostic.into()).unwrap();
    assert!(renderer.context.submission().check_device().is_ok());
    assert!(matches!(
        crate::app::poll_content(&mut renderer, &mut session),
        Err(ViewerError::Gpu(message)) if message == diagnostic
    ));
    renderer.errors = original_errors;
    assert!(events.borrow().is_empty());
    session.shutdown().unwrap();
    renderer.drain().unwrap();
    drop(session);
    assert_eq!(
        *events.borrow(),
        [
            RetainedEvent::FirstPresentedDrawable {
                generation,
                outcome: FirstPresentedDrawableOutcome::Failed(
                    FirstPresentedDrawableFailure::Shutdown
                ),
            },
            RetainedEvent::Shutdown,
        ]
    );
}

pub(super) fn first_drawable_completes_on_idle_poll(
    event_loop: &EventLoop<()>,
    window: &Arc<Window>,
) {
    let (mut renderer, host) = start_native_readback(event_loop, window);
    let generation = host.accepted_generation();
    let frame = renderer.submitted_frame();
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = Session::new(host, &mut driver);
    let deadline = Instant::now() + Duration::from_secs(10);
    while events.borrow().is_empty() {
        renderer.poll().unwrap();
        let pending = Content::poll(&mut session, &mut renderer).unwrap();
        assert!(pending || !events.borrow().is_empty());
        assert!(
            Instant::now() < deadline,
            "idle drawable delivery timed out"
        );
        std::thread::yield_now();
    }
    assert_eq!(renderer.submitted_frame(), frame);
    session.shutdown().unwrap();
    renderer.drain().unwrap();
    drop(session);
    assert!(matches!(
        events.borrow().as_slice(),
        [RetainedEvent::FirstPresentedDrawable {
            generation: completed_generation,
            outcome: FirstPresentedDrawableOutcome::Completed { frame: completed_frame, .. },
        }, RetainedEvent::Shutdown] if (*completed_generation, *completed_frame) == (generation, frame)
    ));
}

pub(super) fn first_drawable_reports_device_loss_after_handoff(
    event_loop: &EventLoop<()>,
    window: &Arc<Window>,
) {
    let (mut renderer, host) = start_native_readback(event_loop, window);
    let generation = host.accepted_generation();
    renderer.drain().unwrap();
    assert!(renderer.first_drawable_pending.is_some());
    assert!(host.render.first_drawable_events.is_empty());
    renderer.context.device().destroy();
    let _ = renderer.context.device().poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(5)),
    });
    assert!(renderer.context.submission().check_device().is_err());

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = Session::new(host, &mut driver);
    assert!(matches!(
        crate::app::poll_content(&mut renderer, &mut session),
        Err(ViewerError::Gpu(_))
    ));
    session.shutdown().unwrap();
    assert_eq!(
        *events.borrow(),
        [
            RetainedEvent::FirstPresentedDrawable {
                generation,
                outcome: FirstPresentedDrawableOutcome::Failed(
                    FirstPresentedDrawableFailure::Mapping
                ),
            },
            RetainedEvent::Shutdown,
        ]
    );
}
