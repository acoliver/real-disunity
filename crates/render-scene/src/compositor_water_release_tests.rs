//! What water keeps and releases when a game draws it in place of the stock passes.
use super::*;
use worldrunner_render_plan::{
    SceneWaterFlowCoordinates, SceneWaterSeedCoordinates, TextureHandle,
};

fn endpoint_body() -> SceneWaterBody {
    let mut body = water_body();
    body.material.flow = Some(TextureHandle::from_raw(0));
    body.material.flow_coordinates = Some(SceneWaterFlowCoordinates {
        origin_millimeters: [-5000, -2000],
        tile_millimeters: [10_000, 7000],
        mode: SceneWaterSeedCoordinates::EndpointClamped,
    });
    body
}

fn stock_resources_present(renderer: &mut ConfiguredFrameRenderer) -> bool {
    renderer
        .renderer_mut()
        .water
        .as_ref()
        .is_some_and(|water| water.stock.is_some())
}

#[test]
fn replaced_water_has_no_stock_resources_after_build_resize_and_reconfigure() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut settings = configuration(StockReplacement::WATER, NO_READS, true, false);
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(u64::MAX))
            .unwrap();
    assert!(!stock_resources_present(&mut renderer), "after build");
    settings.frame.size = [7, 4];
    renderer.reconfigure(&context, settings.clone()).unwrap();
    assert!(!stock_resources_present(&mut renderer), "after resize");
    settings.frame.size = [9, 6];
    renderer.reconfigure(&context, settings).unwrap();
    assert!(!stock_resources_present(&mut renderer), "after reconfigure");
}

#[test]
fn replaced_water_keeps_its_lent_inputs_after_resize() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let mut body = water_body();
    body.material.normal = Some(TextureHandle::from_raw(0));
    let mut settings = configuration(StockReplacement::WATER, NO_READS, true, false);
    settings.water = vec![body];
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(u64::MAX))
            .unwrap();
    // Views made here differ from the ones a rebuilt water would create for itself.
    let environment = crate::water::receivers::empty_environment(context.device());
    let inputs = vec![[Some(environment[1].clone()), None, None]];
    let water = renderer.renderer_mut().water.as_mut().unwrap();
    water.environment.clone_from(&environment);
    water.environment_intensity_micro = 2_500_000;
    water.surface_inputs.clone_from(&inputs);
    settings.frame.size = [7, 4];
    renderer.reconfigure(&context, settings).unwrap();
    let water = renderer.renderer_mut().water.as_ref().unwrap();
    assert_eq!(
        water.settings[0].material.normal,
        Some(TextureHandle::from_raw(0))
    );
    assert_eq!(water.environment, environment);
    assert_eq!(water.environment_intensity_micro, 2_500_000);
    assert_eq!(water.surface_inputs, inputs);
}

#[test]
fn replaced_water_releases_endpoint_seed_and_mesh_body_resources() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut mesh = endpoint_body();
    mesh.surface = SceneWaterSurface::Mesh {
        positions_millimeters: vec![[0, 0], [10_000, 0], [0, 10_000]].into(),
        indices: vec![0, 1, 2].into(),
    };
    let mut settings = configuration(StockReplacement::WATER, NO_READS, true, false);
    settings.water = vec![endpoint_body(), mesh];
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    assert!(
        !stock_resources_present(&mut renderer),
        "endpoint and mesh bodies"
    );
}

#[test]
fn replaced_water_rejects_malformed_body_with_the_stock_error() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let malformed = SceneWaterBody {
        roughness_micro: 1_000_001,
        ..water_body()
    };
    let build = |replacement| {
        let mut settings = configuration(replacement, NO_READS, true, false);
        settings.water = vec![malformed.clone()];
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX))
            .err()
            .expect("malformed water is refused")
            .to_string()
    };
    assert_eq!(
        build(StockReplacement::WATER),
        build(StockReplacement::NONE)
    );
}
