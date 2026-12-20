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

/// A windowed session whose renderer is on the render thread, with an overlay's first drawable
/// requested and the frame that presents it in flight. The events it delivered are cleared, so
/// the caller sees only what follows.
fn start_native_readback<'a>(
    event_loop: &EventLoop<UserEvent>,
    window: &Arc<Window>,
    driver: &'a mut DrawableEvents,
    events: &Rc<RefCell<Vec<RetainedEvent>>>,
) -> Session<'a> {
    let scene = super::super::retained_tests::source();
    let size = window.inner_size();
    let host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [size.width, size.height],
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut session = Session::new(host, driver);
    session
        .start_rendering(event_loop.owned_display_handle(), window.clone(), None)
        .unwrap();
    render_one_native_submission(&mut session);
    assert!(session.with_renderer(|renderer| {
        renderer.first_drawable_capture.is_none() && renderer.first_drawable_pending.is_none()
    }));
    session.with_renderer(|renderer| renderer.drain()).unwrap();
    Content::host(&mut session)
        .apply(RetainedUpdate::Ui(crate::retained::opaque_overlay()))
        .unwrap();
    let generation = Content::host(&mut session).accepted_generation();
    Content::host(&mut session)
        .request_first_presented_drawable(generation)
        .unwrap();
    session
        .with_renderer_and_host(|renderer, host| renderer.publish_retained(host))
        .unwrap();
    assert_eq!(Content::host(&mut session).ready_generation(), generation);
    render_one_native_submission(&mut session);
    assert!(session.with_renderer(|renderer| renderer.first_drawable_pending.is_some()));
    assert!(Content::host(&mut session).drawable_events.is_empty());
    events.borrow_mut().clear();
    session
}

fn render_one_native_submission(session: &mut Session<'_>) {
    let serial = session.with_renderer(|renderer| renderer.context.submission().submitted_serial());
    session.draw_for_test().unwrap();
    session.settle_for_test().unwrap();
    assert_eq!(
        session.with_renderer(|renderer| renderer.context.submission().submitted_serial()),
        serial + 1
    );
}

pub(super) fn shutdown_with_first_drawable_in_flight(
    event_loop: &EventLoop<UserEvent>,
    window: &Arc<Window>,
) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = start_native_readback(event_loop, window, &mut driver, &events);
    let generation = Content::host(&mut session).accepted_generation();
    // The device is healthy. An unrelated renderer error must not turn into Mapping.
    let (send, errors) = std::sync::mpsc::channel();
    let diagnostic = "injected uncaptured validation error";
    send.send(diagnostic.into()).unwrap();
    let (healthy, original_errors) = session.with_renderer(move |renderer| {
        let original = std::mem::replace(&mut renderer.errors, errors);
        (
            renderer.context.submission().check_device().is_ok(),
            original,
        )
    });
    assert!(healthy);
    session.poll().unwrap();
    session.settle_for_test().unwrap();
    assert!(matches!(
        Content::poll(&mut session),
        Err(ViewerError::Gpu(message)) if message == diagnostic
    ));
    session.with_renderer(move |renderer| renderer.errors = original_errors);
    assert!(events.borrow().is_empty());
    Content::shutdown(&mut session).unwrap();
    Content::end_rendering(&mut session).unwrap();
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
    event_loop: &EventLoop<UserEvent>,
    window: &Arc<Window>,
) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = start_native_readback(event_loop, window, &mut driver, &events);
    let generation = Content::host(&mut session).accepted_generation();
    let frame = session.with_renderer(|renderer| renderer.submitted_frame());
    let deadline = Instant::now() + Duration::from_secs(10);
    while events.borrow().is_empty() {
        let pending = Content::poll(&mut session).unwrap();
        assert!(pending || !events.borrow().is_empty());
        assert!(
            Instant::now() < deadline,
            "idle drawable delivery timed out"
        );
        std::thread::yield_now();
    }
    assert_eq!(
        session.with_renderer(|renderer| renderer.submitted_frame()),
        frame
    );
    Content::shutdown(&mut session).unwrap();
    Content::end_rendering(&mut session).unwrap();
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
    event_loop: &EventLoop<UserEvent>,
    window: &Arc<Window>,
) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = DrawableEvents(events.clone());
    let mut session = start_native_readback(event_loop, window, &mut driver, &events);
    let generation = Content::host(&mut session).accepted_generation();
    session.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(session.with_renderer(|renderer| renderer.first_drawable_pending.is_some()));
    assert!(Content::host(&mut session).drawable_events.is_empty());
    let lost = session.with_renderer(|renderer| {
        renderer.context.device().destroy();
        let _ = renderer.context.device().poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        });
        renderer.context.submission().check_device().is_err()
    });
    assert!(lost);

    session.poll().unwrap();
    session.settle_for_test().unwrap();
    assert!(matches!(
        Content::poll(&mut session),
        Err(ViewerError::Gpu(_))
    ));
    Content::settle_device_lost(&mut session);
    Content::shutdown(&mut session).unwrap();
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
