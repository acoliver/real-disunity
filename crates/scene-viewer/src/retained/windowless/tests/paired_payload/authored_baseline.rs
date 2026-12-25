use super::{authored_cohort, authored_metadata, authored_setup};
use crate::{
    RenderClock, RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick,
    SharedGpu, ViewerOptions,
    renderer::{ExpectedPending, paired_recipe_waiting},
};
use std::{time::Duration, time::Instant};
use worldrunner_render_scene::Viewport;

#[derive(Default)]
struct Driver {
    events: Vec<RetainedEvent>,
}

impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.push(event.clone());
        Ok(())
    }
}

#[test]
fn authored_stock_baseline_uses_the_original_guarded_first_redraw_and_refuses_submit() {
    assert!(!paired_recipe_waiting(false, false));

    let mut options: ViewerOptions = crate::tests::options();
    options.size = [64, 64];
    options.render_clock = RenderClock::Fixed(Duration::ZERO);

    let mut gpu = SharedGpu::headless_for_test();
    let (device, _) = gpu
        .device(
            &options,
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let setup = authored_setup::authored_setup(device.limits().max_texture_dimension_2d).unwrap();
    drop(device);
    let startup = gpu.windowless_startup_expectation().unwrap();
    let expected_view = match &setup.updates[0] {
        crate::RetainedUpdate::World(world) => world.view,
        _ => panic!("authored baseline must begin with World"),
    };
    let mut driver = Driver::default();
    let host = RetainedHost::new(setup.scene.clone(), options).unwrap();
    let mut run = host
        .windowless_with_startup_proof(&mut driver, gpu, startup)
        .unwrap();
    let cohort = authored_cohort::admit_authored_cohort(&mut run, setup, 2)
        .unwrap_or_else(|error| panic!("authored cohort refused: {}", error.diagnostic()));

    assert_admitted_cohort(&mut run, &cohort);
    arm_expected_stock_redraw(&mut run, &cohort, &expected_view);
    assert_refused_stock_redraw(&mut run);
    drop(run);
    assert!(
        !driver
            .events
            .iter()
            .any(|event| matches!(event, RetainedEvent::Presented { .. }))
    );
}

fn assert_admitted_cohort(
    run: &mut crate::WindowlessRetained<'_>,
    cohort: &authored_cohort::AuthoredCohort,
) {
    assert_eq!(cohort.expected_generation, 2);
    assert!(
        run.host()
            .render
            .captures
            .paired_plain_waiting(cohort.capture_id, cohort.expected_generation,)
    );
    let accumulated = run
        .host_mut()
        .lent()
        .captures
        .has_waiting_accumulated_recipe();
    assert!(!accumulated);
    assert!(!paired_recipe_waiting(false, accumulated));
    assert!(run.host_mut().lent().game_screen.is_none());
}

fn arm_expected_stock_redraw(
    run: &mut crate::WindowlessRetained<'_>,
    cohort: &authored_cohort::AuthoredCohort,
    expected_view: &worldrunner_render_scene::SceneView,
) {
    let frame = run.paired_next_frame().unwrap();
    let expected = ExpectedPending {
        id: cohort.capture_id,
        generation: cohort.expected_generation,
        frame,
        time: Duration::ZERO,
        scene: authored_metadata::expected_statistics(authored_metadata::StatisticsRoute::Stock),
        history: crate::TemporalHistoryReset::None,
        viewport: Viewport {
            width: 64,
            height: 64,
        },
    };
    let original = crate::renderer::OriginalGuard::new(
        Instant::now() + Duration::from_secs(30),
        None,
        expected_view,
        0,
        crate::renderer::ExpectedRoute::NoOffer,
        crate::renderer::ScreenRoute::Stock,
        Some((cohort.capture_id, cohort.expected_generation)),
    );
    run.session
        .paired_delivery_arm((expected, original))
        .expect("the first guarded redraw should arm once");
}

fn assert_refused_stock_redraw(run: &mut crate::WindowlessRetained<'_>) {
    let refused = run.frame_settled();
    assert!(
        matches!(
            &refused,
            Err(crate::ViewerError::Driver(message))
                if message == "paired submit refused: atlas and role verification and PairedMaps handoff required"
        ),
        "the first guarded redraw must refuse submission, got {refused:?}"
    );
    assert!(run.is_closed());
    assert_eq!(run.session.frame, 0);
    // No frame was submitted: the next frame ID is still the first one.
    assert_eq!(
        run.with_renderer(|renderer| renderer.paired_next_frame()),
        0
    );
}
