use super::*;
use crate::retained::prepared_scene;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_scene::Viewport;

#[test]
fn environment_admission_refuses_large_filtered_cube_without_mutating_live_state() {
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    context.submission().census().set_capacity(u64::MAX);
    let small = prepared_scene(4);
    let large = prepared_scene(8);
    let profile = crate::tests::CLAMP;
    let mut presentation = presentation(&context, &large, profile);
    let small_bytes = resident_bytes(&context, &small);
    let large_bytes = resident_bytes(&context, &large);
    assert!(large_bytes > small_bytes);
    assert_eq!(large_bytes - small_bytes, mip_storage_delta(4, 8));
    assert_large_refusal(&context, &large, profile, &mut presentation, large_bytes);
}

fn resident_bytes(context: &GpuContext, scene: &RenderScene) -> u64 {
    worldrunner_render_scene::draw::PreparedScene::new(scene)
        .unwrap()
        .resident_allocations()
        .merged()
        .gpu_bytes(&context.device().limits())
        .unwrap()
}

fn assert_large_refusal(
    context: &GpuContext,
    large: &RenderScene,
    profile: crate::FrameProfile,
    presentation: &mut Presentation,
    large_bytes: u64,
) {
    let census = context.submission().census();
    let before = LiveState {
        census: census.snapshot(),
        scheduler_bytes: presentation
            .scheduler
            .resident_bytes(&context.device().limits())
            .unwrap(),
        generation: presentation.scheduler.generation(),
        color: presentation.targets.color.texture().clone(),
        serial: context.submission().submitted_serial(),
    };
    let transient =
        worldrunner_render_scene::draw::source_environment::transient_allocations(large)
            .unwrap()
            .gpu_bytes(&context.device().limits())
            .unwrap();
    assert!(transient > 0 && transient < large_bytes);
    // The resident scene alone would fit; it is refused with the storage its preparation needs.
    let uniforms = u64::try_from(
        large.resources().materials().len()
            * worldrunner_render_scene::pipeline::MATERIAL_UNIFORM_BYTES,
    )
    .unwrap();
    let required = large_bytes + transient + uniforms;
    let capacity = u64::try_from(before.census.total()).unwrap() + required - 1;
    census.set_capacity(capacity);
    let result = environment::new_resident(
        context,
        large,
        None,
        profile,
        presentation,
        &mut super::texture_tiers::TextureTiers::default(),
        None,
    );
    let refusal = match result {
        Err(crate::ViewerError::Configuration(
            worldrunner_render_gpu::configuration::ConfigurationError::Memory(refusal),
        )) => refusal,
        Err(error) => panic!("expected large filtered cube refusal, got {error:?}"),
        Ok(_) => panic!("the large filtered cube was admitted"),
    };
    assert_eq!(refusal.class, ResourceClass::RenderTarget);
    assert_eq!(refusal.bytes, required);
    assert_eq!(refusal.free, required - 1);
    assert_unchanged(context, presentation, &before);
    assert_eq!(census.capacity(), Some(capacity));
}

fn presentation(
    context: &GpuContext,
    scene: &RenderScene,
    profile: crate::FrameProfile,
) -> Presentation {
    let viewport = Viewport {
        width: 8,
        height: 8,
    };
    Presentation::new(
        context,
        crate::presentation::COLOR,
        [viewport; 2],
        profile,
        scene.effects(),
        &crate::presentation::PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap()
}

struct LiveState {
    census: worldrunner_render_gpu::census::CensusSnapshot,
    scheduler_bytes: u64,
    generation: u64,
    color: wgpu::Texture,
    serial: u64,
}

fn assert_unchanged(context: &GpuContext, presentation: &Presentation, before: &LiveState) {
    assert_eq!(context.submission().census().snapshot(), before.census);
    assert_eq!(
        presentation
            .scheduler
            .resident_bytes(&context.device().limits())
            .unwrap(),
        before.scheduler_bytes
    );
    assert_eq!(presentation.scheduler.generation(), before.generation);
    assert_eq!(presentation.targets.color.texture(), &before.color);
    assert_eq!(context.submission().submitted_serial(), before.serial);
}

fn mip_storage_delta(small: u32, large: u32) -> u64 {
    let mip_bytes = |side: u32| {
        let mut total = 0u64;
        let mut level = side;
        loop {
            total += u64::from(level) * u64::from(level) * 6 * 8;
            if level == 1 {
                return total;
            }
            level /= 2;
        }
    };
    mip_bytes(large) - mip_bytes(small)
}
