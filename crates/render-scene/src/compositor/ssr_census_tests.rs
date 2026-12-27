use super::*;
use crate::device::GpuContext;
use worldrunner_render_gpu::census::{CensusSnapshot, ResourceClass};
use worldrunner_render_gpu::configuration::{
    AllocationBudget, AllocationBudgetPolicy, ConfigurationError,
};
use worldrunner_render_plan::{SceneSsr, SceneSsrPyramid};
use worldrunner_render_post::ToneMap;

fn configuration() -> RendererConfiguration {
    let mut configuration =
        RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    configuration.ssao = Some(crate::ssr::neutral_ao());
    configuration
}

fn expected_ssr_bytes() -> u64 {
    let radiance_levels: [[u32; 2]; 4] = [[5, 3], [3, 2], [2, 1], [1, 1]];
    let radiance = radiance_levels
        .iter()
        .map(|[width, height]| u64::from(width * height) * 8)
        .sum::<u64>();
    let final_depth = radiance_levels
        .iter()
        .map(|[width, height]| u64::from(width * height) * 4)
        .sum::<u64>();
    let environment = 6 * 8 + 8;
    let forward_products = 2 * 5 * 3 * 8;
    let material = 5 * 3 * 8;
    let uniforms = 224 + 16;
    let staging = 3 * 192;
    let snapshot_colors = 3 * 5 * 3 * 8;
    let snapshot_depths = 6 * 5 * 3 * 4;
    let snapshot_uniforms = 3 * 304;
    let snapshot_staging = 3 * 192;
    let snapshots = snapshot_colors + snapshot_depths + snapshot_uniforms + snapshot_staging;
    radiance
        + final_depth
        + environment
        + forward_products
        + material
        + uniforms
        + staging
        + snapshots
}

fn assert_ssr_targets(renderer: &ConfiguredFrameRenderer) {
    let ssr = renderer.state.current().ssr.as_ref().unwrap();
    let targets = ssr.textures();
    assert_eq!(targets.len(), 11);
    assert_eq!(ssr.settings.radiance_pyramid, SceneSsrPyramid::SixLevels);
    assert_eq!(ssr.confidence_target().mip_level_count(), 1);
    assert_eq!(
        [
            ssr.confidence_target().width(),
            ssr.confidence_target().height()
        ],
        [5, 3]
    );
    let expected_levels = [[5, 3], [3, 2], [2, 1], [1, 1]];
    for (target, extent) in targets[3..7].iter().zip(expected_levels) {
        assert_eq!([target.width(), target.height()], extent);
        assert_eq!(target.format(), wgpu::TextureFormat::Rgba16Float);
        assert_eq!(target.mip_level_count(), 1);
    }
    for (target, extent) in targets[7..].iter().zip(expected_levels) {
        assert_eq!([target.width(), target.height()], extent);
        assert_eq!(target.format(), wgpu::TextureFormat::R32Float);
    }
}

fn assert_replacement_refused(
    renderer: &mut ConfiguredFrameRenderer,
    context: &GpuContext,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    configuration: RendererConfiguration,
    generation: u64,
    replacement_peak: u64,
) {
    let before_refusal = census.snapshot();
    let refused = renderer.replace_scene(
        context,
        configuration,
        SceneFrameConfiguration {
            budget: AllocationBudgetPolicy::Fixed(AllocationBudget(replacement_peak - 1)),
            environment: None,
            route: None,
            scene: None,
        },
    );
    match refused {
        Err(ConfigurationError::Budget { required, budget }) => {
            assert_eq!((required, budget), (replacement_peak, replacement_peak - 1));
        }
        other => panic!("expected typed budget refusal, got {other:?}"),
    }
    assert_eq!(renderer.generation(), generation);
    assert_eq!(renderer.configuration().ssr, None);
    assert_eq!(census.snapshot(), before_refusal);
}

fn assert_only_ssr_render_targets_added(plain: &CensusSnapshot, enabled: &CensusSnapshot) {
    for (class, plain_bytes) in plain.classes() {
        let expected_delta = if class == ResourceClass::RenderTarget {
            expected_ssr_bytes()
        } else {
            0
        };
        assert_eq!(enabled.get(class) - plain_bytes, expected_delta);
    }
}

#[test]
fn one_configured_renderer_replaces_ssr_and_retires_its_generation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let census = context.submission().census().clone();
    let baseline = census.snapshot();
    let mut plain = configuration();
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, plain.clone(), AllocationBudget(1_000_000)).unwrap();
    let plain_live = census.snapshot();
    let baseline_bytes = renderer.resident_bytes(&context.device().limits()).unwrap();
    let generation = renderer.generation();
    let prepass = plain.prepass_metadata();
    assert!(prepass.is_some());
    plain.ssr = Some(SceneSsr::default());
    let replacement_peak = baseline_bytes * 2 + expected_ssr_bytes();
    assert_replacement_refused(
        &mut renderer,
        &context,
        &census,
        plain.clone(),
        generation,
        replacement_peak,
    );

    renderer
        .replace_scene(
            &context,
            plain.clone(),
            SceneFrameConfiguration {
                budget: AllocationBudgetPolicy::Fixed(AllocationBudget(replacement_peak)),
                environment: None,
                route: None,
                scene: None,
            },
        )
        .unwrap();
    let enabled = census.snapshot();
    assert_only_ssr_render_targets_added(&plain_live, &enabled);
    assert_eq!(
        enabled.get(ResourceClass::RenderTarget) - plain_live.get(ResourceClass::RenderTarget),
        expected_ssr_bytes()
    );
    assert_eq!(renderer.generation(), generation + 1);
    assert_eq!(renderer.budget(), AllocationBudget(replacement_peak));
    assert_ssr_targets(&renderer);
    assert_eq!(renderer.configuration().frame_slots, 3);
    assert_eq!(renderer.configuration().prepass_metadata(), prepass);
    assert_eq!(renderer.snapshot_statistics().slots, 3);

    plain.ssr = None;
    renderer.reconfigure(&context, plain).unwrap();
    assert_eq!(renderer.generation(), generation + 2);
    assert_eq!(renderer.configuration().ssr, None);
    assert_eq!(renderer.snapshot_statistics().slots, 0);
    assert_eq!(census.snapshot(), plain_live);
    drop(renderer);
    assert_eq!(census.snapshot(), baseline);
}
