pub(super) fn retained_page_capture_present(event_loop: &EventLoop<UserEvent>, window: &Arc<Window>) {
    let scene = crate::retained::layered_scene();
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
    .unwrap()
    .with_capture_limit(1)
    .unwrap();
    host.apply_with_pages(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    let id = host.request_capture_with_pages(1).unwrap();
    present_retained(&mut renderer, &mut host);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.render.captures.waiting.len(), 1);
    assert!(matches!(
        host.request_capture_with_pages(1),
        Err(crate::CaptureRequestError::BackPressure { limit: 1 })
    ));
    let cold = page_result(&mut renderer, &mut host, id);
    let next = renderer.streaming.captures.next_frame();
    let id = host.request_capture_with_pages(1).unwrap();
    let warm = page_result(&mut renderer, &mut host, id);
    assert_eq!(warm.0, next);
    assert_eq!(cold.1, warm.1);
    cancel_waiting_pages(&mut renderer, host);
    renderer.drain().unwrap();
}

fn cancel_waiting_pages(renderer: &mut Renderer, mut host: RetainedHost) {
    renderer
        .resident
        .scene_mut()
        .invalidate_terrain_pages([0.0; 2], [1.0; 2]);
    let id = host.request_capture_with_pages(1).unwrap();
    present_retained(renderer, &mut host);
    assert_eq!(host.render.captures.waiting.len(), 1);
    let cancelled = Rc::new(RefCell::new(None));
    let mut consumer = Consumer(cancelled.clone());
    let mut session = Session::new(host, &mut consumer);
    session.shutdown().unwrap();
    assert!(
        matches!(*cancelled.borrow(), Some(RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::Cancelled, .. }) if actual == id)
    );
}

fn page_result(
    renderer: &mut Renderer,
    host: &mut RetainedHost,
    id: u64,
) -> (u64, worldrunner_render_scene::offscreen::RgbaImage) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        renderer.poll().unwrap();
        renderer.collect_retained(host).unwrap();
        if let Some(RetainedEvent::Capture {
            id: actual,
            outcome: RetainedCaptureOutcome::Completed { frame, image, .. },
            ..
        }) = host.take_capture_event()
        {
            assert_eq!(actual, id);
            return (frame, image);
        }
        let _ = renderer.render_retained(host).unwrap();
        assert!(Instant::now() < deadline, "page capture timed out");
        std::thread::yield_now();
    }
}

use super::*;
use crate::{
    RetainedCaptureOutcome, RetainedDriver, RetainedEvent, RetainedHost, RetainedTick,
    RetainedUpdate, app::Content, app::surface::Surface, retained::Session,
};
use std::{cell::RefCell, rc::Rc};

struct Consumer(Rc<RefCell<Option<RetainedEvent>>>);
impl RetainedDriver for Consumer {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        panic!("completion polling must not tick the simulation");
    }
    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if matches!(
            event,
            RetainedEvent::Input(crate::RetainedInput::Occluded(true))
        ) {
            host.set_cursor_grab(crate::CursorGrabMode::None)
                .map_err(|error| error.to_string())?;
            host.set_cursor_visible(true)
                .map_err(|error| error.to_string())?;
        }
        if matches!(event, RetainedEvent::Capture { .. }) {
            *self.0.borrow_mut() = Some(event.clone());
            host.request_exit();
        }
        Ok(())
    }
}

pub(super) fn retained_capture_present(event_loop: &EventLoop<UserEvent>, window: &Arc<Window>) {
    let scene = super::super::retained_tests::source();
    let size = window.inner_size();
    let viewport = worldrunner_render_scene::Viewport {
        width: size.width,
        height: size.height,
    };
    let mut host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [size.width, size.height],
            ..crate::tests::options()
        },
    )
    .unwrap()
    .with_capture_limit(1)
    .unwrap();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    let id = host.request_capture(1).unwrap();
    assert!(matches!(
        host.request_capture(1),
        Err(crate::CaptureRequestError::BackPressure { limit: 1 })
    ));
    let completed = Rc::new(RefCell::new(None));
    let mut consumer = Consumer(completed.clone());
    let mut session = Session::new(host, &mut consumer);
    session
        .start_rendering(event_loop.owned_display_handle(), window.clone(), None)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        session.poll().unwrap();
        session.draw_for_test().unwrap();
        session.settle_for_test().unwrap();
        if session.frames_finished_for_test() > 0 {
            break;
        }
        assert!(Instant::now() < deadline, "submission timed out");
        std::thread::yield_now();
    }
    let event = collect_without_redraw(&mut session, window, &completed);
    assert_capture(event, id, viewport);
    session
        .with_renderer(|renderer| renderer.drain())
        .unwrap();
}

fn collect_without_redraw(
    session: &mut Session<'_>,
    window: &Arc<Window>,
    completed: &Rc<RefCell<Option<RetainedEvent>>>,
) -> RetainedEvent {
    session.window_ready(window.clone());
    Surface::resize(&mut *session, [0, 0]).unwrap();
    session.surface_size([0, 0]);
    session.event(&winit::event::WindowEvent::Occluded(true), None);
    assert!(session.take_failure().is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    while completed.borrow().is_none() {
        session.poll().unwrap();
        assert!(
            Instant::now() < deadline,
            "capture delivery timed out without redraw"
        );
        std::thread::yield_now();
    }
    assert!(Surface::viewport(&*session).is_none());
    assert!(session.exit_requested());
    completed.borrow_mut().take().unwrap()
}

fn assert_capture(event: RetainedEvent, id: u64, size: worldrunner_render_scene::Viewport) {
    let RetainedEvent::Capture {
        id: received,
        generation,
        outcome,
    } = event
    else {
        panic!("missing capture event");
    };
    assert_eq!((received, generation), (id, 1));
    let RetainedCaptureOutcome::Completed { frame, image, .. } = outcome else {
        panic!("capture cancelled");
    };
    assert_eq!(frame, 0);
    assert_eq!(image.viewport, size);
    let offset = ((size.height / 2 * size.width + size.width / 2) * 4) as usize;
    assert_eq!(&image.pixels[offset..offset + 4], [255, 255, 255, 255]);
}

pub(super) fn first_drawable_is_bound_to_queued_generation(
    event_loop: &EventLoop<UserEvent>,
    window: &Arc<Window>,
) {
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
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let dimensions = [size.width, size.height];
    host.apply(RetainedUpdate::World(std::sync::Arc::new(
        crate::retained::synthetic_world_contribution(dimensions, [1.0, 0.0, 0.0, 1.0], None),
    )))
    .unwrap();
    host.request_first_presented_drawable(1).unwrap();
    host.apply(RetainedUpdate::World(std::sync::Arc::new(
        crate::retained::synthetic_world_contribution(dimensions, [0.0, 1.0, 0.0, 1.0], None),
    )))
    .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        host.request_first_presented_drawable(2),
        Err(crate::FirstPresentedDrawableRequestError::AlreadyPending)
    );
    let requested_frame = renderer.submitted_frame();
    renderer.drain().unwrap();
    host.publish_with(&mut renderer).unwrap();
    assert_eq!(host.render.readiness.published, 2);
    assert!(renderer.first_drawable_pending.is_some());
    assert!(host.drawable_events.is_empty());
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(renderer.submitted_frame(), requested_frame + 1);
    let event = collect_first_drawable(&mut renderer, &mut host);
    let RetainedEvent::FirstPresentedDrawable {
        generation: 1,
        outcome: crate::FirstPresentedDrawableOutcome::Completed { frame, image },
    } = event
    else {
        panic!("generation 1 drawable did not complete");
    };
    assert_eq!(frame, 1);
    assert_eq!(requested_frame, frame);
    let center = ((size.height / 2 * size.width + size.width / 2) * 4) as usize;
    assert_eq!(&image.pixels[center..center + 4], &[255, 0, 0, 255]);
    host.render.first_drawable_generation = None;
    assert_offscreen_first_drawable_failure(&mut renderer, &mut host, dimensions);
    renderer.drain().unwrap();
}

fn collect_first_drawable(renderer: &mut Renderer, host: &mut RetainedHost) -> RetainedEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        renderer.poll().unwrap();
        renderer.collect_retained(host).unwrap();
        if let Some(event) = host.drawable_events.pop_front() {
            // Delivery ends the request, as the session does when it hands the event over.
            if let RetainedEvent::FirstPresentedDrawable { generation, .. } = &event
                && host.first_drawable_request == Some(*generation)
            {
                host.first_drawable_request = None;
            }
            return event;
        }
        assert!(
            Instant::now() < deadline,
            "first drawable readback timed out"
        );
        std::thread::yield_now();
    }
}

fn assert_offscreen_first_drawable_failure(
    renderer: &mut Renderer,
    host: &mut RetainedHost,
    dimensions: [u32; 2],
) {
    host.apply(RetainedUpdate::World(std::sync::Arc::new(
        crate::retained::synthetic_world_contribution(dimensions, [0.0, 0.0, 1.0, 1.0], None),
    )))
    .unwrap();
    host.request_first_presented_drawable(3).unwrap();
    #[cfg(target_os = "linux")]
    {
        if let target::Execution::Surface(surface) = &mut renderer.execution {
            surface
                .acquisitions
                .push_back(wgpu::CurrentSurfaceTexture::Timeout);
        }
        assert!(matches!(
            renderer.render_retained(host).unwrap(),
            Some(FrameOutput::Offscreen)
        ));
        assert!(matches!(
            host.drawable_events.pop_front(),
            Some(RetainedEvent::FirstPresentedDrawable {
                generation: 3,
                outcome: crate::FirstPresentedDrawableOutcome::Failed(
                    crate::FirstPresentedDrawableFailure::Offscreen
                ),
            })
        ));
        assert!(host.drawable_events.is_empty());
        assert!(renderer.first_drawable_capture.is_none());
        assert!(renderer.first_drawable_pending.is_none());
    }
}
