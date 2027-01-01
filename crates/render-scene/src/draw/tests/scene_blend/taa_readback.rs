use super::regressions::{encode_retained_frame, with_effects};
use super::*;
use crate::compositor::FrameRenderer;
use crate::offscreen::OffscreenTarget;
use worldrunner_render_plan::{SceneAntiAlias, SceneSsr};
use worldrunner_render_post::{FrameConfig, Readback, ToneMap};

fn pane_scene(depth_write: bool) -> RenderScene {
    let pane = Surface {
        mode: SceneAlphaMode::Blend(SceneBlend {
            depth_write,
            ..SceneBlend::new(SceneBlendKind::Straight)
        }),
        scale: 2_500_000,
        ..blend(RED, 1_000, SceneBlendKind::Straight)
    };
    let base = fixture_with_effects(
        &[opaque(BLUE, 0), pane],
        false,
        SceneEffectsParts {
            anti_alias: SceneAntiAlias::taa(900_000),
            ..effect_parts()
        },
    );
    let effects = base
        .effects()
        .unwrap()
        .clone()
        .with_ssr(SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    with_effects(&base, effects)
}

fn read_depth(context: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    Readback::new(
        context.device(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([TARGET; 2], texture.format(), 1),
        1_000_000,
    )
    .unwrap()
    .read(context.device(), context.submission(), texture)
    .unwrap()
}

fn depth_at(bytes: &[u8], x: u32, y: u32) -> f32 {
    let offset = ((TARGET * y + x) * 4) as usize;
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn assert_taa_final_depth(
    context: &GpuContext,
    renderer: &FrameRenderer,
    depth_write: bool,
) -> f32 {
    let center = TARGET / 2;
    let depth = renderer.post_water_depth().unwrap();
    let final_depth = read_depth(context, depth.texture());
    // Native single-sample TAA dilates depth over the 3x3 motion footprint. The
    // snapshot unprojects positions while TAA linearizes the device depth directly.
    let expected = (center - 1..=center + 1)
        .flat_map(|y| (center - 1..=center + 1).map(move |x| (x, y)))
        .map(|(x, y)| depth_at(&final_depth, x, y))
        .reduce(f32::min)
        .unwrap();
    let history = read_depth(context, &renderer.taa_depth_history());
    let actual = depth_at(&history, center, center);
    assert!(
        (actual - expected).abs() < 0.001,
        "native TAA history must contain final depth (depth_write={depth_write}): {actual} vs {expected}"
    );
    depth_at(&final_depth, center, center)
}

fn read_frames(context: &GpuContext, depth_write: bool) -> (f32, f32, Vec<[f32; 2]>) {
    let scene = pane_scene(depth_write);
    let mut renderer = FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions {
            taa_velocity: true,
            ..ScenePipelineOptions::new(SCENE_FORMAT, 1)
        },
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let mut target = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: TARGET,
            height: TARGET,
        },
    )
    .unwrap();
    let moving = gpu
        .instance_handles()
        .find(|&handle| gpu.instance(handle).unwrap().0.material() == MaterialHandle::from_raw(0))
        .unwrap();
    for offset in [0, 200] {
        gpu.set_instance_transform(
            moving,
            SceneTransform::from_uniform_scale([offset, 0, 0], MICRO),
        )
        .unwrap();
        let mut encoder = context.submission().begin(context.device()).unwrap();
        encode_retained_frame(
            context,
            &mut encoder,
            &scene,
            &mut renderer,
            &pipelines,
            &mut gpu,
        );
        renderer
            .encode_output(&mut encoder, target.color_view())
            .unwrap();
        target.encode_readback(&mut encoder).unwrap();
        let submission = encoder.finish().submit().unwrap();
        let image = target
            .read_encoded(context, submission.index().unwrap())
            .unwrap();
        let mixed = pixel(&image, TARGET / 2, TARGET / 2);
        assert!(
            mixed[0] > 50 && mixed[2] > 50,
            "the static pane covers the moving object: {mixed:?}"
        );
    }
    assert!(renderer.has_temporal_history());
    let before = renderer.snapshots.as_ref().unwrap()[0]
        .before_alpha
        .as_ref()
        .unwrap();
    (
        depth_at(&read_depth(context, before), TARGET / 2, TARGET / 2),
        assert_taa_final_depth(context, &renderer, depth_write),
        crate::draw::tests::velocity::read_velocity(
            context,
            renderer.targets().velocity_texture().unwrap(),
        ),
    )
}

#[test]
fn taa_reads_final_depth_beside_opaque_motion_behind_a_static_pane() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (before, read_only, motion) = read_frames(&context, false);
    let (before_write, depth_write, motion_write) = read_frames(&context, true);
    let center = (TARGET * (TARGET / 2) + TARGET / 2) as usize;
    assert!(motion[center][0].abs() > 0.01);
    assert_eq!(motion, motion_write);
    assert_eq!(before.to_bits(), before_write.to_bits());
    assert_eq!(read_only.to_bits(), before.to_bits());
    assert!(depth_write > 0.0 && depth_write < before - 0.5);
    println!(
        "temporal input beside opaque velocity {:?}: read-only depth {read_only}, write depth {depth_write}, pre-alpha depth {before}",
        motion[center]
    );
}
