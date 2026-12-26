use super::super::{DirectionalShadowSettings, GpuContext};
use super::{
    context,
    fixture::{scene, settings, view},
    shadowed,
};
use crate::compositor::ColorDepth;
use crate::draw::PreparedScene;
use crate::shadows::ShadowedTarget;
use crate::{SceneView, offscreen::OffscreenTarget, test_support::SceneTestSession};
use worldrunner_render_gpu::{census::ResourceClass, submission::PreparedFrame};

fn prepare_frame(
    context: &GpuContext,
    renderer: &mut super::super::ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    camera: &SceneView,
    target: &OffscreenTarget,
) -> PreparedFrame {
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            encode_frame(context, (renderer, scheduler), camera, target, encoder)
        })
        .unwrap()
}

fn encode_frame(
    context: &GpuContext,
    (renderer, scheduler): (
        &mut super::super::ShadowedScene,
        &mut crate::compositor::FrameRenderer,
    ),
    camera: &SceneView,
    target: &OffscreenTarget,
    encoder: &mut wgpu::CommandEncoder,
) -> Result<(), super::super::ShadowError> {
    renderer.encode_with(
        context,
        camera,
        ColorDepth {
            color: &target.color_attachment(),
            depth: &target.depth_attachment(),
        },
        encoder,
        scheduler,
    )
}

#[test]
fn replaced_shadow_map_stays_counted_until_prepared_frame_is_cancelled() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = super::super::ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let camera = view();
    let target = OffscreenTarget::new(context.device(), camera.viewport()).unwrap();
    let old_bytes = census.snapshot().get(ResourceClass::ShadowMap);
    let old_layer_bytes = u64::from(settings().resolution).pow(2) * 4;
    let layers = old_bytes / old_layer_bytes;
    assert!(layers > 0);
    assert_eq!(old_bytes, layers * old_layer_bytes);

    let prepared = prepare_frame(&context, &mut renderer, &mut scheduler, &camera, &target);
    let next_settings = DirectionalShadowSettings {
        resolution: 64,
        ..settings()
    };
    renderer.set_settings(&context, next_settings).unwrap();
    let new_bytes = layers * u64::from(next_settings.resolution).pow(2) * 4;
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        old_bytes + new_bytes,
        "the prepared command buffer still references the replaced shadow map"
    );

    prepared.cancel();
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), new_bytes);
}

#[test]
fn replaced_shadow_map_stays_counted_through_submission_completion() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = super::super::ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let camera = view();
    let target = OffscreenTarget::new(context.device(), camera.viewport()).unwrap();
    let old_bytes = census.snapshot().get(ResourceClass::ShadowMap);
    let old_layer_bytes = u64::from(settings().resolution).pow(2) * 4;
    let layers = old_bytes / old_layer_bytes;
    assert_eq!(old_bytes, layers * old_layer_bytes);
    let prepared = prepare_frame(&context, &mut renderer, &mut scheduler, &camera, &target);
    let next_settings = DirectionalShadowSettings {
        resolution: 64,
        ..settings()
    };
    renderer.set_settings(&context, next_settings).unwrap();
    let new_bytes = layers * u64::from(next_settings.resolution).pow(2) * 4;
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        old_bytes + new_bytes,
        "the prepared frame retains the replaced shadow map"
    );
    let submission = prepared.submit().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), new_bytes);
}

#[test]
fn shadow_map_replaced_during_encode_retains_the_recorded_generation() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = super::super::ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let old_bytes = census.snapshot().get(ResourceClass::ShadowMap);
    let camera = view();
    let target = OffscreenTarget::new(context.device(), camera.viewport()).unwrap();
    let next_effects = super::with_cascades(source.effects().unwrap(), vec![4_000, 8_000], 0);
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            encode_frame(
                &context,
                (&mut renderer, &mut scheduler),
                &camera,
                &target,
                encoder,
            )?;
            renderer.set_effects(&next_effects)?;
            encode_frame(
                &context,
                (&mut renderer, &mut scheduler),
                &camera,
                &target,
                encoder,
            )
        })
        .unwrap();
    let new_bytes = u64::from(settings().resolution).pow(2) * 2 * 4;
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        old_bytes + new_bytes,
        "both recorded shadow generations remain counted"
    );
    let final_settings = DirectionalShadowSettings {
        resolution: 64,
        ..settings()
    };
    renderer.set_settings(&context, final_settings).unwrap();
    let final_bytes = u64::from(final_settings.resolution).pow(2) * 2 * 4;
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        old_bytes + new_bytes + final_bytes,
        "the frame retains the replacement selected during encode"
    );
    prepared.cancel();
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), final_bytes);
}

#[test]
fn a_shadow_map_the_device_cannot_hold_is_refused_before_creation() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let prepared = PreparedScene::new(&source).unwrap();
    let depth = settings().depth_map_bytes(source.effects());
    // Room for everything the scene holds except the shadow depth map.
    let before = census.snapshot().total();
    census.set_capacity(u64::try_from(before).unwrap() + depth / 2);
    let refused = super::super::ShadowedScene::new(
        &context,
        prepared,
        settings(),
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    );
    let Err(error) = refused else {
        panic!("the shadow map was not refused");
    };
    let message = error.to_string();
    assert!(message.contains(&depth.to_string()), "{message}");
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), 0);
}

fn owner_bytes(census: &worldrunner_render_gpu::census::MemoryCensus, owner: &str) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(name, _)| name == owner)
        .map(|(_, bytes)| bytes)
        .sum()
}

#[test]
fn empty_decal_array_is_shared_by_shadow_frames_and_retires_with_the_scene() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = owner_bytes(census, "empty decal array");
    let renderer = shadowed(
        &context,
        &scene(&[[0, 0, 1_000]], 600_000, None),
        settings(),
    )
    .unwrap();
    assert_eq!(owner_bytes(census, "empty decal array") - before, 4);
    drop(renderer);
    assert_eq!(owner_bytes(census, "empty decal array"), before);
}

#[test]
fn shadow_frames_do_not_keep_the_arrays_of_removed_decals() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = owner_bytes(census, "decal shape array");
    let source = scene(&[[0, 0, 1_000]], 600_000, None)
        .with_decals(vec![crate::draw::tests::decals::decal()])
        .unwrap();
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    assert!(owner_bytes(census, "decal shape array") > before);
    renderer.gpu.set_decal_placements(Vec::new()).unwrap();
    assert_eq!(owner_bytes(census, "decal shape array"), before);
}
