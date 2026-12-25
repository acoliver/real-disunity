use super::*;
use crate::{
    CameraPose, SceneView, Viewport,
    draw::SceneGpu,
    frame::FrameUniform,
    renderer::{ScenePipelineOptions, ScenePipelines, depth::DepthMode},
};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{SceneCamera, SceneWaterBody, SceneWaterSettings, SceneWaterSurface};
use worldrunner_render_post::{AttachmentLoad, AttachmentView, PassSlot, ResourceRef};

fn water_body() -> SceneWaterBody {
    SceneWaterBody {
        material: SceneWaterSettings::STOCK,
        surface: SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: 0,
        east_min_millimeters: -30_000,
        north_min_millimeters: -9_500,
        east_extent_millimeters: 60_000,
        north_extent_millimeters: 18_000,
        color_micro: [50_000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50_000],
        roughness_micro: 200_000,
    }
}

fn frame() -> FrameUniform {
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        Viewport {
            width: 1,
            height: 1,
        },
    )
    .unwrap();
    FrameUniform::new(&view, None).unwrap()
}

#[test]
fn stock_water_declarations_preserve_opaque_color_and_load_it_after_snapshot() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let mut renderer = FrameRenderer::new(&device);
    renderer
        .install_water_bodies(&device, &authority, vec![water_body()])
        .unwrap();
    let schedule = planned_stock_water(&mut renderer, &device, &authority);
    assert_stock_water_plan(&schedule);
}

fn planned_stock_water(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
) -> stock_plan::LogicalSchedule {
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let gpu = SceneGpu::empty(device, authority, &pipelines).unwrap();
    let targets = renderer.targets();
    let color =
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture()).unwrap();
    let base = unshadowed(
        renderer,
        device,
        &stock_plan::SceneInputs {
            gpu: &gpu,
            pipelines: &pipelines,
            color: &color,
            depth: &depth,
            velocity: None,
            depth_mode: DepthMode::Independent,
        },
    )
    .unwrap();
    let uniform = frame();
    let encoder = authority.begin(device).unwrap();
    plan_stock_water(renderer, device, &uniform, &base, encoder)
}

fn plan_stock_water(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    uniform: &FrameUniform,
    base: &stock_plan::Base,
    encoder: worldrunner_render_gpu::submission::RecordingFrame,
) -> stock_plan::LogicalSchedule {
    let opaque = pass_plan::OpaqueRouting::new(&base.passes, Some(base.mesh_alpha));
    renderer
        .set_water_input(uniform, None, &encoder, &opaque)
        .unwrap();
    let environment = stock_plan::Environment {
        config: renderer.targets().config(),
        frame: *uniform,
        slot: 0,
        ssao: renderer.ssao.as_ref(),
        ssr: renderer.ssr.as_ref(),
        water: renderer.water.as_ref(),
        velocity: None,
        ssao_requested: renderer.ssao_requested,
        ssr_requested: renderer.ssr_requested,
        deferred: stock_plan::shape::DeferredShape::for_frame(
            opaque.passes,
            renderer
                .ssao
                .as_ref()
                .map(crate::scene_metadata::SceneMetadata::depth_resource),
        ),
        overlay_depth: renderer.overlay.needs_depth(),
        shadow: false,
    };
    let authored = stock_plan::Authored {
        opaque,
        views: &base.views,
        features: std::slice::from_ref(&base.declaration),
    };
    let schedule = stock_plan::plan_frame(
        device,
        stock_plan::Parts {
            cache: &renderer.plan_cache,
            chain: &mut renderer.chain,
            snapshots: &mut renderer.snapshots,
            overlay: &mut renderer.overlay,
            expected: None,
        },
        &environment,
        &authored,
    )
    .unwrap()
    .schedule
    .as_ref()
    .clone();
    encoder.finish().cancel();
    schedule
}

fn assert_stock_water_plan(schedule: &stock_plan::LogicalSchedule) {
    assert_water_pass_order(schedule);
    let pass_for = |slot| {
        schedule
            .passes
            .iter()
            .find(|pass| pass.slot == slot)
            .unwrap()
    };
    let opaque_color = pass_for(PassSlot::Opaque).color.as_ref().unwrap();
    assert_eq!(opaque_color.store, wgpu::StoreOp::Store);
    let snapshot_pass = pass_for(PassSlot::AfterOpaqueSnapshot);
    let snapshot_color = snapshot_pass.color.as_ref().unwrap();
    let snapshot_feature = schedule
        .snapshot
        .iter()
        .flat_map(|declaration| &declaration.passes)
        .find(|pass| pass.entry() == snapshot_pass.entry())
        .expect("stock water declares an opaque color snapshot");
    assert!(
        snapshot_feature.reads.contains(&opaque_color.resource),
        "the production snapshot declaration must read the Opaque main color"
    );
    let water_pass = pass_for(PassSlot::TransparentWater);
    let water_feature = schedule
        .retained
        .iter()
        .flat_map(|declaration| &declaration.passes)
        .find(|pass| pass.entry() == water_pass.entry())
        .expect("the installed WaterRegistration supplies the retained water pass");
    assert!(
        water_feature.reads.contains(&snapshot_color.resource),
        "the retained water FeaturePass must read the snapshot pass's actual color output"
    );

    let water_color = water_pass.color.as_ref().unwrap();
    assert_eq!(
        water_color.resource, opaque_color.resource,
        "TransparentWater must retain the Opaque main-color ResourceRef"
    );
    assert!(
        matches!(water_color.load, AttachmentLoad::Load),
        "TransparentWater must load the Opaque main color so the scene survives water"
    );

    let mut declarations = schedule.features.clone();
    declarations.extend(schedule.screen.iter().cloned());
    declarations.extend(schedule.reflection.iter().cloned());
    declarations.extend(schedule.snapshot.iter().cloned());
    declarations.extend(schedule.retained.iter().cloned());
    worldrunner_render_post::validate_frame(&schedule.passes, &declarations, &[])
        .expect("the generated stock-water declarations validate as a frame");
}

fn assert_water_pass_order(schedule: &stock_plan::LogicalSchedule) {
    let slots: Vec<_> = schedule
        .passes
        .iter()
        .filter(|pass| {
            matches!(
                pass.slot,
                PassSlot::Opaque | PassSlot::AfterOpaqueSnapshot | PassSlot::TransparentWater
            )
        })
        .map(|pass| pass.slot)
        .collect();
    assert_eq!(
        slots,
        [
            PassSlot::Opaque,
            PassSlot::AfterOpaqueSnapshot,
            PassSlot::TransparentWater
        ],
        "stock water must follow Opaque and its opaque color snapshot"
    );
}
