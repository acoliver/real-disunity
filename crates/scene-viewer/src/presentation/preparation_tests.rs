#[test]
fn source_preparation_cancellation_releases_only_pending_storage() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let mut presentation = fixed(&context);
    let limits = context.device().limits();
    let baseline = presentation.scheduler.resident_bytes(&limits).unwrap();
    let reservation = presentation
        .prepare_scene(&context, &prepared(&source(128)))
        .unwrap();
    let output = prepared(&source(128))
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    assert!(presentation.scheduler.resident_bytes(&limits).unwrap() > baseline + output);
    drop(reservation.transient);
    assert_eq!(
        presentation.scheduler.resident_bytes(&limits).unwrap(),
        baseline + output
    );
    drop(reservation.resident);
    assert_eq!(
        presentation.scheduler.resident_bytes(&limits).unwrap(),
        baseline
    );
    assert_eq!(presentation.scheduler.generation(), 0);
}

use super::*;
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_plan::{
    RenderScene, SceneResources, SceneSpecularCube, SceneSpecularPreparation, SceneTexture,
};

pub(crate) fn source(size: u32) -> RenderScene {
    let scene = crate::renderer::retained_tests::source();
    let mut textures = scene.resources().textures().to_vec();
    textures.push(SceneTexture::SpecularCube(
        SceneSpecularCube::rgba16_float(1, 1, vec![0; 48].into())
            .unwrap()
            .with_preparation(SceneSpecularPreparation {
                convention: worldrunner_render_plan::SceneSpecularConvention::default(),
                cube_size: size,
                mip_count: size.ilog2() + 1,
                samples: 1,
                source_lod_tail: 1,
            })
            .unwrap(),
    ));
    let resources = SceneResources::new(textures, scene.resources().materials().to_vec()).unwrap();
    scene
        .with_resources(
            resources,
            scene.geometry().clone(),
            scene.effects().cloned(),
        )
        .unwrap()
}

fn prepared(scene: &RenderScene) -> worldrunner_render_scene::draw::PreparedScene {
    worldrunner_render_scene::draw::PreparedScene::new(scene).unwrap()
}

#[test]
fn source_preparation_admission_preserves_presentation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let mut presentation = crate::presentation::fixtures::presentation(
        &context,
        COLOR,
        Viewport {
            width: 8,
            height: 8,
        },
    );
    let generation = presentation.scheduler.generation();
    let color = presentation.targets.color.texture().clone();
    let _reservation = presentation
        .prepare_scene(&context, &prepared(&source(4)))
        .unwrap();
    assert_eq!(presentation.scheduler.generation(), generation);
    assert_eq!(presentation.targets.color.texture(), &color);
}

#[test]
fn environment_preparation_peak_uses_shared_census_capacity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(128);
    let prepared = prepared(&scene);
    let limits = context.device().limits();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(prepared.scene())
            .unwrap()
            .validate(&limits)
            .unwrap();
    assert!(transient > 0);
    let baseline = fixed(&context).scheduler.resident_bytes(&limits).unwrap();
    let mut presentation = fixed(&context);
    let census = context.submission().census();
    let before = census.snapshot();
    let transient_gpu =
        worldrunner_render_scene::draw::source_environment::transient_allocations(prepared.scene())
            .unwrap()
            .gpu_bytes(&limits)
            .unwrap();
    let resident_gpu = prepared
        .resident_allocations()
        .merged()
        .gpu_bytes(&limits)
        .unwrap();
    let uniforms = u64::try_from(
        scene.resources().materials().len()
            * worldrunner_render_scene::pipeline::MATERIAL_UNIFORM_BYTES,
    )
    .unwrap();
    let requested = transient_gpu + resident_gpu + uniforms;
    let peak = u64::try_from(before.total()).unwrap() + requested;
    census.set_capacity(peak - 1);

    let result = presentation.prepare_scene(&context, &prepared);

    assert!(matches!(
        result,
        Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
            if refusal.bytes == requested && refusal.free == requested - 1
    ));
    assert_eq!(presentation.scheduler.resident_bytes(&limits), Ok(baseline));
    assert_eq!(census.snapshot(), before);
    census.set_capacity(peak);
    let admitted = presentation.prepare_scene(&context, &prepared).unwrap();
    let resident = prepared
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    let reserved = || presentation.scheduler.resident_bytes(&limits).unwrap();
    // The scheduler holds descriptors. The upload charges actual resources at creation.
    assert_eq!(reserved(), baseline + transient + resident);
    assert_eq!(census.free(), Some(requested));
    drop(admitted.transient);
    assert_eq!(reserved(), baseline + resident);
    drop(admitted.resident);
    assert_eq!(reserved(), baseline);
    assert_eq!(census.free(), Some(requested));
    assert_eq!(census.snapshot(), before);
}

#[test]
fn full_scene_material_uniforms_are_in_census_preflight_only() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(4);
    let prepared = prepared(&scene);
    let limits = context.device().limits();
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(prepared.scene())
            .unwrap();
    let resident = prepared.resident_allocations().merged();
    let materials = u64::try_from(scene.resources().materials().len()).unwrap();
    assert!(materials > 0);
    let uniforms = materials
        * u64::try_from(worldrunner_render_scene::pipeline::MATERIAL_UNIFORM_BYTES).unwrap();
    let requested =
        transient.gpu_bytes(&limits).unwrap() + resident.gpu_bytes(&limits).unwrap() + uniforms;
    let descriptors = transient.validate(&limits).unwrap() + resident.validate(&limits).unwrap();
    let mut presentation = fixed(&context);
    let census = context.submission().census();
    let before = census.snapshot();
    let live = u64::try_from(before.total()).unwrap();
    let baseline = presentation.scheduler.resident_bytes(&limits).unwrap();
    let generation = presentation.scheduler.generation();
    census.set_capacity(live + requested - 1);

    let refusal = match presentation.prepare_scene(&context, &prepared) {
        Err(ViewerError::Configuration(ConfigurationError::Memory(refusal))) => refusal,
        Err(error) => panic!("expected a memory refusal, got {error:?}"),
        Ok(_) => panic!("a scene one byte over the free room was admitted"),
    };

    assert_eq!((refusal.bytes, refusal.free), (requested, requested - 1));
    assert_eq!(presentation.scheduler.resident_bytes(&limits), Ok(baseline));
    assert_eq!(presentation.scheduler.generation(), generation);
    assert_eq!(census.snapshot(), before);

    census.set_capacity(live + requested);
    let admitted = presentation.prepare_scene(&context, &prepared).unwrap();
    assert_eq!(presentation.scheduler.generation(), generation);
    // The scheduler holds texture and mesh descriptors only, and the upload charges the census.
    assert_eq!(
        presentation.scheduler.resident_bytes(&limits),
        Ok(baseline + descriptors)
    );
    assert_eq!(census.free(), Some(requested));
    drop(admitted.transient);
    drop(admitted.resident);
    assert_eq!(presentation.scheduler.resident_bytes(&limits), Ok(baseline));
    assert_eq!(census.snapshot(), before);
}

pub(crate) fn fixed(context: &worldrunner_render_scene::device::GpuContext) -> Presentation {
    let size = Viewport {
        width: 8,
        height: 8,
    };
    context.submission().census().set_capacity(u64::MAX);
    Presentation::new(
        context,
        COLOR,
        [size, size],
        crate::tests::CLAMP,
        None,
        &PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap()
}

/// Leaves exactly the room `replace` asks for beside the resident scene, then replaces.
/// The request must be the new generation alone: the resident cube is already counted.
fn replace_in_exact_room(
    context: &worldrunner_render_scene::device::GpuContext,
    presentation: &mut Presentation,
    replace: impl Fn(&mut Presentation) -> Result<(), ViewerError>,
) {
    let authority = context.submission();
    authority
        .await_completion_record(
            context.device(),
            authority.submitted_serial(),
            std::time::Instant::now() + std::time::Duration::from_secs(30),
        )
        .unwrap();
    presentation.scheduler.collect();
    let census = authority.census();
    let live = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(live);
    let bytes = match replace(presentation) {
        Err(ViewerError::Configuration(ConfigurationError::Memory(refusal))) => {
            assert_eq!(refusal.free, 0);
            refusal.bytes
        }
        other => panic!("expected a census refusal, got {other:?}"),
    };
    assert_eq!(presentation.scheduler.generation(), 0);
    census.set_capacity(live + bytes - 1);
    assert!(replace(presentation).is_err());
    assert_eq!(presentation.scheduler.generation(), 0);
    census.set_capacity(live + bytes);
    replace(presentation).unwrap();
    assert_eq!(presentation.scheduler.generation(), 1);
    let generation = presentation.scheduler.configuration().allocations();
    assert_eq!(generation.gpu_bytes(&context.device().limits()), Ok(bytes));
}

#[test]
fn source_resident_resize_counts_cube_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(128);
    let mut presentation = fixed(&context);
    let _resident = resident(&context, &scene, &mut presentation);
    let size = Viewport {
        width: 8,
        height: 8,
    };
    let capture_size = Viewport {
        width: 9,
        height: 8,
    };
    replace_in_exact_room(&context, &mut presentation, |presentation| {
        presentation.resize(&context, size, capture_size)
    });
}

#[test]
fn source_resident_settings_replacement_counts_cube_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(128);
    let mut presentation = fixed(&context);
    let _resident = resident(&context, &scene, &mut presentation);
    let mut settings = presentation.scheduler.configuration().clone();
    settings.clear_color = wgpu::Color::WHITE;
    replace_in_exact_room(&context, &mut presentation, |presentation| {
        Ok(presentation
            .scheduler
            .reconfigure(&context, settings.clone())?)
    });
}

fn resident(
    context: &worldrunner_render_scene::device::GpuContext,
    scene: &RenderScene,
    presentation: &mut Presentation,
) -> worldrunner_render_scene::draw::SceneGpu {
    let reservation = presentation
        .prepare_scene(context, &prepared(scene))
        .unwrap();
    let pipelines = worldrunner_render_scene::renderer::ScenePipelines::new(
        context.device(),
        worldrunner_render_scene::renderer::ScenePipelineOptions::new(COLOR, 1),
    )
    .unwrap();
    let mut gpu = worldrunner_render_scene::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        prepared(scene),
        &pipelines,
        None,
    )
    .unwrap();
    gpu.retain_resource_reservation(reservation.resident);
    drop(reservation.transient);
    gpu
}
