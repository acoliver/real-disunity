#[test]
fn first_drawable_request_accepts_only_an_exact_queued_generation_once() {
    let mut host = host();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    assert_eq!(host.accepted_generation(), 1);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(
        host.request_first_presented_drawable(0),
        Err(crate::FirstPresentedDrawableRequestError::AlreadyPresented { generation: 0 })
    );
    assert_eq!(
        host.request_first_presented_drawable(2),
        Err(crate::FirstPresentedDrawableRequestError::UnknownGeneration { generation: 2 })
    );
    host.request_first_presented_drawable(1).unwrap();
    assert_eq!(
        host.request_first_presented_drawable(1),
        Err(crate::FirstPresentedDrawableRequestError::AlreadyPending)
    );
    host.render.captures.cancel();
    host.take_capture_event();
}

#[test]
fn first_drawable_rejects_unknown_and_exiting_requests() {
    let mut host = host();
    assert_eq!(
        host.request_first_presented_drawable(1),
        Err(crate::FirstPresentedDrawableRequestError::UnknownGeneration { generation: 1 })
    );
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    host.request_first_presented_drawable(1).unwrap();
    host.request_exit();
    assert_eq!(
        host.request_first_presented_drawable(2),
        Err(crate::FirstPresentedDrawableRequestError::Exiting)
    );
}
#[test]
fn first_drawable_rejects_a_generation_older_than_publication() {
    let mut host = host();
    host.render.readiness.accepted = 2;
    host.accepted_generation = 2;
    host.published.generation = 2;
    assert_eq!(
        host.request_first_presented_drawable(1),
        Err(crate::FirstPresentedDrawableRequestError::StaleGeneration {
            generation: 1,
            published: 2,
        })
    );
}

#[test]
fn recipe_admission_is_bounded_and_cancelled_reservations_release_on_delivery() {
    let mut host = host();
    let hdr = || {
        RetainedCaptureRecipe::new(
            1,
            1,
            CaptureJitter::None,
            false,
            vec![CaptureOutput::LinearHdr],
            u64::MAX,
        )
        .unwrap()
    };
    host.size = [2048, 2048];
    let id = host.request_capture_recipe(0, hdr()).unwrap();
    assert!(matches!(
        host.request_capture_recipe(0, hdr()),
        Err(CaptureRequestError::RecipeBudget { .. })
    ));
    assert_eq!(host.render.captures.outstanding.len(), 1);
    host.render.captures.cancel();
    assert!(!host.render.captures.reservations.is_empty());
    assert!(
        matches!(host.take_capture_event(), Some(RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::Cancelled, .. }) if actual == id)
    );
    assert!(host.render.captures.reservations.is_empty());
    host.request_capture_recipe(0, hdr()).unwrap();
}

#[test]
fn unavailable_execution_modes_are_rejected_without_consuming_request_ids() {
    let mut host = host();
    for output in [
        CaptureOutput::Depth,
        CaptureOutput::Normals,
        CaptureOutput::AmbientOcclusion,
        CaptureOutput::SsrConfidence,
    ] {
        let recipe =
            RetainedCaptureRecipe::new(1, 1, CaptureJitter::None, false, vec![output], u64::MAX)
                .unwrap();
        assert_eq!(
            host.request_capture_recipe(0, recipe),
            Err(CaptureRequestError::FeatureUnavailable { output })
        );
    }
    assert_eq!(host.request_capture(0).unwrap(), 0);
}

mod recipe_pool;

use super::*;
use crate::{RetainedHost, RetainedInput, RetainedUpdate};

fn host() -> RetainedHost {
    RetainedHost::new(crate::tests::scene(false), crate::tests::options())
        .unwrap()
        .with_capture_limit(2)
        .unwrap()
}

#[test]
fn requests_are_bounded_until_notification_delivery() {
    let mut host = host();
    let first = host.request_capture(0).unwrap();
    let second = host.request_capture(0).unwrap();
    assert_ne!(first, second);
    assert_eq!(
        host.request_capture(0),
        Err(CaptureRequestError::BackPressure { limit: 2 })
    );
    host.render.captures.cancel();
    assert_eq!(
        host.request_capture(0),
        Err(CaptureRequestError::BackPressure { limit: 2 })
    );
    assert!(
        matches!(host.take_capture_event(), Some(RetainedEvent::Capture {
        id, generation: 0, outcome: RetainedCaptureOutcome::Cancelled,
    }) if id == first)
    );
    host.request_capture(0).unwrap();
}

#[test]
fn unknown_superseded_and_exiting_requests_are_typed() {
    let mut host = host();
    assert_eq!(
        host.request_capture(1),
        Err(CaptureRequestError::UnknownGeneration { generation: 1 })
    );
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    host.publish_front();
    assert_eq!(
        host.request_capture(0),
        Err(CaptureRequestError::Superseded {
            generation: 0,
            ready: 1
        })
    );
    host.request_exit();
    assert_eq!(host.request_capture(1), Err(CaptureRequestError::Exiting));
}

#[test]
fn zero_capture_limit_is_rejected() {
    assert!(host().with_capture_limit(0).is_err());
}

#[test]
fn recipe_pages_and_accumulation_storage_fail_admission_without_consuming_ids() {
    let mut host = host();
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        u64::MAX,
    )
    .unwrap();
    assert_eq!(
        host.request_capture_recipe(0, recipe.clone().with_page_dependency()),
        Err(CaptureRequestError::PagingDisabled { generation: 0 })
    );
    let plain = recipe.storage_bytes([64, 64]).unwrap();
    let mut sampled = recipe;
    sampled.supersample = 2;
    let spatial = sampled.storage_bytes([64, 64]).unwrap();
    assert!(spatial > plain * 4);
    sampled.temporal_samples = 32;
    assert_eq!(sampled.storage_bytes([64, 64]).unwrap(), spatial);
    sampled.max_bytes = spatial - 1;
    assert!(matches!(
        host.request_capture_recipe(0, sampled),
        Err(CaptureRequestError::RecipeBudget { .. })
    ));
    assert_eq!(host.request_capture(0).unwrap(), 0);
}

fn host_with_pending_ssr() -> RetainedHost {
    let mut host = host();
    host.options.frame_profile = crate::FrameProfile::Hdr {
        samples: 4,
        tone_map: crate::ToneMap::Reinhard,
    };
    let effects = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_ssr(worldrunner_render_plan::SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    host.apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    host
}

#[test]
fn accumulated_feature_output_is_refused_before_reserving_a_capture() {
    let mut host = host_with_pending_ssr();
    let recipe = |samples| {
        RetainedCaptureRecipe::new(
            1,
            samples,
            CaptureJitter::None,
            false,
            vec![CaptureOutput::SsrConfidence],
            u64::MAX,
        )
        .unwrap()
    };
    assert_eq!(
        host.request_capture_recipe(1, recipe(2)),
        Err(CaptureRequestError::UnsupportedRecipe)
    );
    assert!(host.render.captures.waiting.is_empty());
    assert!(host.render.captures.reservations.is_empty());
    assert_eq!(host.request_capture_recipe(1, recipe(1)), Ok(0));
}

#[test]
fn feature_availability_uses_requested_generation_and_counts_native_storage() {
    let mut host = host_with_pending_ssr();
    let make = |output| {
        RetainedCaptureRecipe::new(1, 1, CaptureJitter::None, false, vec![output], u64::MAX)
            .unwrap()
    };
    assert_eq!(
        host.request_capture_recipe(0, make(CaptureOutput::Depth)),
        Err(CaptureRequestError::FeatureUnavailable {
            output: CaptureOutput::Depth
        })
    );
    let id = host
        .request_capture_recipe(1, make(CaptureOutput::SsrConfidence))
        .unwrap();
    let reserved = host.render.captures.reservations[&id];
    let mut packed = make(CaptureOutput::SsrConfidence);
    packed.frame_samples = 4;
    assert_eq!(reserved, packed.storage_bytes(host.size).unwrap());
    assert!(
        reserved
            > make(CaptureOutput::SsrConfidence)
                .storage_bytes(host.size)
                .unwrap()
    );
    host.render.captures.cancel();
    host.take_capture_event().unwrap();
    assert!(host.render.captures.reservations.is_empty());
    host.size = [2048, 2048];
    host.request_capture_recipe(1, make(CaptureOutput::Normals))
        .unwrap();
    assert!(matches!(
        host.request_capture_recipe(1, make(CaptureOutput::Normals)),
        Err(CaptureRequestError::RecipeBudget { .. })
    ));
}

#[test]
fn ao_capture_budget_uses_requested_generations_native_format() {
    use worldrunner_render_plan::{SceneEffects, SceneEffectsParts, SceneSsaoReceiver};
    let mut host = host();
    host.size = [33, 2];
    host.options.frame_profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let initial = host.scene().effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *initial.sky(),
        sun: *initial.sun(),
        ambient: *initial.ambient(),
        shadows: initial.shadows().clone(),
        camera: *initial.camera(),
        grading: *initial.grading(),
        post: vec![],
        anti_alias: *initial.anti_alias(),
        ssao: Some(worldrunner_render_plan::SceneSsao {
            receiver: SceneSsaoReceiver::DepthAwareGather,
            depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
            kernel: worldrunner_render_plan::SceneSsaoKernel::Hemisphere,
            filter: worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
    })
    .unwrap();
    host.apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    let make = |max| {
        RetainedCaptureRecipe::new(
            1,
            1,
            CaptureJitter::None,
            false,
            vec![CaptureOutput::AmbientOcclusion],
            max,
        )
        .unwrap()
    };
    assert_eq!(make(u64::MAX).storage_bytes(host.size), Ok(1552));
    assert_eq!(
        host.request_capture_recipe(1, make(2839)),
        Err(CaptureRequestError::RecipeBudget {
            required: 2840,
            limit: 2839
        })
    );
    let id = host.request_capture_recipe(1, make(2840)).unwrap();
    assert_eq!(id, 0);
    assert_eq!(host.render.captures.reservations[&id], 2840);
}

fn submitted_scene() -> super::super::statistics::SceneStatistics {
    let pages = super::super::statistics::TerrainPageStatistics {
        requested: 4,
        resident: 1,
        pending: 3,
    };
    super::super::statistics::SceneStatistics {
        terrain_pages: pages,
        passes: worldrunner_render_scene::draw::PassDrawStatistics {
            opaque_objects: super::super::statistics::ObjectDraws {
                meshes: super::super::statistics::DrawCount {
                    calls: 2,
                    instances: 3,
                },
                ..Default::default()
            },
            ..Default::default()
        },
        decals_visible: 1,
        decals_total: 4,
        ..Default::default()
    }
}

#[test]
fn capture_completion_keeps_submitted_readiness_and_generation() {
    let mut host = host();
    let id = host.request_capture(0).unwrap();
    let image = RgbaImage {
        viewport: worldrunner_render_scene::Viewport {
            width: 1,
            height: 1,
        },
        pixels: vec![0; 4],
    };
    let scene = submitted_scene();
    let generation = host.render.captures.waiting.front().unwrap().1;
    host.render.captures.complete(
        id,
        generation,
        &super::CaptureCompletion {
            frame: 7,
            time: std::time::Duration::ZERO,
            scene,
            temporal_history_reset: crate::TemporalHistoryReset::CameraCut,
        },
        crate::RetainedCaptureSample {
            frame: 7,
            ordinal: 0,
            renderer_generation: 0,
            scene_submission: 11,
            submission: 11,
        },
        image,
        #[cfg(feature = "test-support")]
        None,
    );
    host.render.readiness.published = 1;
    let RetainedEvent::Capture {
        outcome: RetainedCaptureOutcome::Completed {
            frame, observation, ..
        },
        generation,
        ..
    } = host.take_capture_event().unwrap()
    else {
        panic!("completed capture")
    };
    assert_eq!(frame, 7);
    assert_eq!(generation, 0);
    assert_eq!(observation.generation, 0);
    assert_eq!(observation.scene, scene);
    assert_eq!(
        observation.temporal_history_reset,
        crate::TemporalHistoryReset::CameraCut
    );
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_accepts_exact_waiting_public_request_at_queued_generation() {
    let mut host = host();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    assert_eq!(host.ready_generation(), 0);
    let id = host.request_capture(1).unwrap();
    assert!(host.render.captures.paired_plain_waiting(id, 1));
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
    assert!(!host.render.captures.paired_plain_waiting(id + 1, 1));
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_rejects_geometry_origin_even_with_dependency_removed() {
    let mut host = host();
    let id = host.request_capture_with_geometry(0).unwrap();
    assert!(host.render.captures.geometry.remove(&id));
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_rejects_recipe_origin_even_with_same_output() {
    let mut host = host();
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        u64::MAX,
    )
    .unwrap();
    let id = host.request_capture_recipe(0, recipe).unwrap();
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
    host.render.captures.recipes.remove(&id);
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_rejects_conflicting_duplicate_waiting_row() {
    let mut host = host();
    let id = host.request_capture(0).unwrap();
    host.render.captures.waiting.push_back((id, 1, true));
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_requires_current_outstanding_tuple_without_pages() {
    let mut host = host();
    let id = host.request_capture(0).unwrap();
    host.render.captures.waiting[0].2 = true;
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
    host.render.captures.waiting[0].2 = false;
    assert!(host.render.captures.paired_plain_waiting(id, 0));
    host.render.captures.outstanding.insert(id, 1);
    assert!(!host.render.captures.paired_plain_waiting(id, 0));
}

#[cfg(feature = "test-support")]
#[test]
fn paired_plain_cannot_reappear_after_cancel_or_event_delivery() {
    let mut host = host();
    let cancelled = host.request_capture(0).unwrap();
    host.render.captures.cancel();
    host.render
        .captures
        .waiting
        .push_back((cancelled, 0, false));
    assert!(!host.render.captures.paired_plain_waiting(cancelled, 0));
    // Even losing the queued notification cannot revive the origin marker.
    let event = host.render.captures.events.pop_front().unwrap();
    assert!(!host.render.captures.paired_plain_waiting(cancelled, 0));
    host.render.captures.events.push_back(event);
    host.render.captures.waiting.clear();
    host.take_capture_event().unwrap();

    let delivered = host.request_capture(0).unwrap();
    let removed = host.render.captures.waiting.pop_front().unwrap();
    host.render.captures.events.push_back(super::CaptureEvent {
        id: delivered,
        generation: 0,
        outcome: RetainedCaptureOutcome::Cancelled,
        record: None,
    });
    host.take_capture_event().unwrap();
    host.render.captures.waiting.push_back(removed);
    host.render.captures.outstanding.insert(delivered, 0);
    host.capture_counts.undelivered += 1;
    assert!(!host.render.captures.paired_plain_waiting(delivered, 0));
}

fn route_recipe(samples: u32) -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        samples,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        u64::MAX,
    )
    .unwrap()
}

#[test]
fn paired_recipe_gate_classifies_waiting_accumulated_recipe() {
    let mut host = host();
    assert!(!host.render.captures.has_waiting_accumulated_recipe());
    host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert!(!host.render.captures.has_waiting_accumulated_recipe());
    host.request_capture_recipe(0, route_recipe(2)).unwrap();
    assert!(host.render.captures.has_waiting_accumulated_recipe());
}

#[test]
fn paired_recipe_gate_sees_accumulated_after_plain_at_queued_generation() {
    let mut host = host();
    host.request_capture(0).unwrap();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    assert_eq!(host.ready_generation(), 0);
    host.request_capture_recipe(1, route_recipe(2)).unwrap();
    let waiting = host.render.captures.waiting.clone();
    assert!(host.render.captures.has_waiting_accumulated_recipe());
    assert_eq!(host.render.captures.waiting, waiting);
    assert_eq!(host.ready_generation(), 0);
}

#[test]
fn paired_recipe_gate_ignores_accumulated_metadata_without_waiting_row() {
    let mut host = host();
    let recipe = host.request_capture_recipe(0, route_recipe(2)).unwrap();
    assert!(host.render.captures.has_waiting_accumulated_recipe());
    assert_eq!(host.render.captures.waiting.pop_front().unwrap().0, recipe);
    host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert!(host.render.captures.recipes.contains_key(&recipe));
    assert!(!host.render.captures.has_waiting_accumulated_recipe());
}

fn request_srgb(host: &mut RetainedHost) -> Result<u64, CaptureRequestError> {
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        20_480,
    )
    .unwrap();
    host.request_capture_recipe(0, recipe)
}

fn display_change(host: &mut RetainedHost, physical_size: [u32; 2], scale_factor: f64) {
    let change = RetainedInput::DisplayChanged {
        scale_factor,
        physical_size,
    };
    assert_eq!(host.input(change.clone()), [change]);
    assert_eq!(host.size(), physical_size);
}

fn assert_returned_resize(
    host: &mut RetainedHost,
    events: &[RetainedInput],
    physical_size: [u32; 2],
    scale_factor: f64,
) {
    assert_eq!(host.size(), physical_size);
    assert_eq!(
        events,
        [
            RetainedInput::DisplayChanged {
                scale_factor,
                physical_size
            },
            RetainedInput::Resized(physical_size),
        ]
    );
    assert!(host.input(RetainedInput::Resized(physical_size)).is_empty());
}

#[test]
fn returning_resize_after_display_change_admits_exact_fit() {
    let mut host = host();
    let exact = [32, 32];
    host.input(RetainedInput::Resized(exact));
    assert_eq!(host.size(), exact);
    assert_eq!(request_srgb(&mut host), Ok(0));
    display_change(&mut host, [64, 64], 2.5);
    assert_eq!(
        request_srgb(&mut host),
        Err(CaptureRequestError::RecipeBudget {
            required: 49_152,
            limit: 20_480,
        })
    );

    let events = host.input(RetainedInput::Resized(exact));
    assert_eq!(request_srgb(&mut host), Ok(1));
    assert_returned_resize(&mut host, &events, exact, 2.5);
}

#[test]
fn returning_resize_after_display_change_refuses_oversized_capture() {
    let mut host = host();
    let large = [64, 64];
    let refusal = Err(CaptureRequestError::RecipeBudget {
        required: 49_152,
        limit: 20_480,
    });
    host.input(RetainedInput::Resized(large));
    assert_eq!(host.size(), large);
    assert_eq!(request_srgb(&mut host), refusal);
    display_change(&mut host, [32, 32], 1.5);

    let events = host.input(RetainedInput::Resized(large));
    assert_eq!(request_srgb(&mut host), refusal);
    assert_returned_resize(&mut host, &events, large, 1.5);
    display_change(&mut host, large, 2.5);
    let events = host.input(RetainedInput::Resized([32, 32]));
    assert_eq!(request_srgb(&mut host), Ok(0));
    assert_returned_resize(&mut host, &events, [32, 32], 2.5);
}
