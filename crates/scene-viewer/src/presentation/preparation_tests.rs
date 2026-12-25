#[test]
fn source_preparation_cancellation_releases_only_pending_storage() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let mut presentation = fixed(&context, &source(128));
    let limits = context.device().limits();
    let baseline = presentation.scheduler.resident_bytes(&limits).unwrap();
    let reservation = presentation
        .prepare_scene(&context, &prepared(&source(128)), None)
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
use worldrunner_render_plan::{
    RenderScene, SceneResources, SceneSpecularCube, SceneSpecularPreparation, SceneTexture,
};

pub(crate) fn source(size: u32) -> RenderScene {
    let scene = crate::renderer::retained_tests::source();
    let mut textures = scene.resources().textures().to_vec();
    textures.push(SceneTexture::SpecularCube(
        SceneSpecularCube::rgba16_float(1, 1, vec![0; 48].into_boxed_slice())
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
        .prepare_scene(&context, &prepared(&source(4)), None)
        .unwrap();
    assert_eq!(presentation.scheduler.generation(), generation);
    assert_eq!(presentation.targets.color.texture(), &color);
}

pub(crate) fn fixed(
    context: &worldrunner_render_scene::device::GpuContext,
    scene: &RenderScene,
) -> Presentation {
    let size = Viewport {
        width: 8,
        height: 8,
    };
    let settings =
        RendererConfiguration::new([8, 8], COLOR, worldrunner_render_post::ToneMap::Clamp);
    let mut peak = settings.allocations();
    peak.extend(settings.allocations());
    peak.extend(planning::additional(size, None));
    peak.extend(planning::additional(size, None));
    peak.extend(worldrunner_render_scene::draw::source_environment::allocations(scene).unwrap());
    let limits = context.device().limits();
    let cubes = worldrunner_render_scene::draw::source_environment::resident_allocations(scene);
    let stored = prepared(scene)
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap()
        - cubes.validate(&limits).unwrap();
    peak.buffer("scene textures and meshes", stored, 1);
    let bytes = peak.validate(&context.device().limits()).unwrap();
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
            budget: crate::PresentationBudget(bytes).into(),
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap()
}

#[test]
fn source_resident_resize_counts_cube_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(128);
    let mut presentation = fixed(&context, &scene);
    let _resident = resident(&context, &scene, &mut presentation);
    presentation
        .resize(
            &context,
            Viewport {
                width: 8,
                height: 8,
            },
            Viewport {
                width: 9,
                height: 8,
            },
        )
        .unwrap();
    assert_eq!(presentation.scheduler.generation(), 1);
}

#[test]
fn source_resident_settings_replacement_counts_cube_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let scene = source(128);
    let mut presentation = fixed(&context, &scene);
    let _resident = resident(&context, &scene, &mut presentation);
    let mut settings = presentation.scheduler.configuration().clone();
    settings.clear_color = wgpu::Color::WHITE;
    presentation
        .scheduler
        .reconfigure(&context, settings)
        .unwrap();
    assert_eq!(presentation.scheduler.generation(), 1);
}

fn resident(
    context: &worldrunner_render_scene::device::GpuContext,
    scene: &RenderScene,
    presentation: &mut Presentation,
) -> worldrunner_render_scene::draw::SceneGpu {
    let reservation = presentation
        .prepare_scene(context, &prepared(scene), None)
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
