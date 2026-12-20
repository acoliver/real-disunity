//! A frame's recorded passes, draw counts and publications under the draw contract.
//!
//! Draws return what they counted and the scene features stage it after recording, where they
//! used to stage it while drawing. The records below were taken before that change (engine
//! df9e43265) and must not move: the same passes in the same order, the same per-pass draw
//! counts, effect facts and published view selections. Every pinned value is decided on the CPU
//! (selection, cascade matrices from the CPU fit, the plan), so it holds on any adapter.
use super::*;
use crate::compositor::FrameRenderer;
use worldrunner_render_post::ToneMap;

/// Four casters spread over four cascades, ground terrain, water, SSAO (which adds the
/// depth/normal prepass) and screen-space reflections.
fn source() -> RenderScene {
    let base = scene(
        &[
            [0, 0, 1_000],
            [0, 1_100, 1_000],
            [0, 1_700, 1_000],
            [0, 2_600, 1_000],
        ],
        600_000,
        None,
    );
    let mut parts = fixture::effects_parts(600_000);
    parts.shadows = SceneShadowCascades::new(vec![650, 1_200, 2_000, 3_500], 100_000).unwrap();
    parts.ssao = Some(SceneSsao {
        receiver: worldrunner_render_plan::SceneSsaoReceiver::Nearest,
        depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
        kernel: worldrunner_render_plan::SceneSsaoKernel::Hemisphere,
        filter: worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox,
        radius_millimeters: 2000,
        intensity_micro: 1_000_000,
        sample_count: 16,
        bias_millimeters: 10,
        horizon_angle_millidegrees: 90_000,
    });
    parts.water = Some(SceneWaterBody {
        material: worldrunner_render_plan::SceneWaterSettings::STOCK,
        surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: -100,
        color_micro: [50_000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50_000],
        roughness_micro: 200_000,
        east_min_millimeters: -3_000,
        north_min_millimeters: -3_000,
        east_extent_millimeters: 6_000,
        north_extent_millimeters: 6_000,
    });
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_ssr(SceneSsr {
            enabled: true,
            max_steps: 32,
            thickness_millimeters: 100,
            roughness_cutoff_micro: 600_000,
            resolution_scale_micro: 500_000,
            ..Default::default()
        })
        .unwrap();
    let with_effects = RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap();
    super::terrain::terrain_scene(&with_effects, false, true)
}

/// What one submitted frame recorded and published, as text: the passes the scene features
/// drew in order, the scene statistics, and the camera and cascade view statistics.
fn frame_record(resident: &ShadowedScene) -> String {
    let passes = crate::scene_metadata::EXECUTED_PASSES.with_borrow(Clone::clone);
    let statistics = resident.gpu.statistics();
    let views: Vec<_> = std::iter::once(resident.gpu.view_stats())
        .chain((0..4).map(|index| resident.gpu.cascade_view_stats(index)))
        .collect();
    format!(
        "passes {passes:?}\npass draws {:?}\neffects {:?}\nterrain geometry {:?}\nviews {views:?}",
        statistics.passes, statistics.effects, statistics.terrain_geometry
    )
}

/// FNV-1a over the record, so the pin is one number per frame.
fn digest(record: &str) -> u64 {
    record.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn encode_frame(context: &GpuContext, resident: &mut ShadowedScene, frame: &mut FrameRenderer) {
    crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    super::ssao::encode(context, resident, frame).unwrap();
}

/// Frame 1 selects every view and draws every cascade: the record from engine main 320ecd493,
/// taken before draws returned their counts, on Metal. Cascade counts are pre-cull submissions,
/// so their instance totals include candidates that GPU culling later rejects. Frame 2 repeats
/// the selections and draws no cascade, since every map is still up to date. Frame 3 follows a
/// moved caster and redraws only the cascades it reaches, cascades 1 to 3. Frames 2 and 3 are
/// recorded on RADV under the
/// redraw-only-when-changed contract.
const PINNED: [u64; 3] = [
    2_447_318_117_715_527_969,
    4_346_457_919_558_563_093,
    938_153_183_250_243_426,
];

#[test]
fn gpu_draw_contract_keeps_each_frames_passes_counts_and_publications() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = source();
    let size = [view().viewport().width, view().viewport().height];
    let mut frame = FrameRenderer::hdr(
        &context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let mut resident = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let mut records = Vec::new();
    encode_frame(&context, &mut resident, &mut frame);
    records.push(frame_record(&resident));
    encode_frame(&context, &mut resident, &mut frame);
    records.push(frame_record(&resident));
    let moved = resident.gpu.instance_handles().nth(2).unwrap();
    let (object, _) = resident.gpu.instance(moved).unwrap();
    let mut transform = *object.transform();
    transform.position_millimeters[0] += 400;
    resident
        .gpu
        .set_instance_transform(moved, transform)
        .unwrap();
    encode_frame(&context, &mut resident, &mut frame);
    records.push(frame_record(&resident));
    let digests = records
        .iter()
        .map(|record| digest(record))
        .collect::<Vec<_>>();
    assert_eq!(
        digests,
        PINNED,
        "frame records:\n{}",
        records.join("\n---\n")
    );
}
