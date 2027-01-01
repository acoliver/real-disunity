//! Frames that draw registered groups: a group pipeline the device refuses, record buffers that
//! outlive their registration, and a records program that reads set 3.
use super::super::deferred_refusals::{executed_passes, forget_executed_passes};
use super::groups::{group_program, registered_group_program};
use super::*;
use crate::compositor::{ColorDepth, ConfiguredFrameRenderer, RendererConfiguration};
use crate::draw::DrawCount;
use crate::shadows::ShadowError;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::PrepareError;
use worldrunner_render_post::{AttachmentView, FrameConfig, FrameError, ResourceRef};

const RED: [u8; 4] = [204, 102, 51, 255];

fn fragment(source: &'static str) -> StageModule {
    StageModule {
        source: StageSource::Wgsl(Arc::from(source)),
        entry_point: "fs_group".into(),
        kind: StageKind::Fragment,
    }
}

/// The registered group with a program in place of the one of its format.
fn group_drawn_with(program: crate::object::GameMaterialProgram) -> GameMaterialPrograms {
    let group = registered_group_program().groups()[0].clone();
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs.register_group(group).unwrap();
    programs
}

/// A group whose pipeline the device refuses: its integer output does not fit the route's
/// colour target.
fn refused_pipeline_programs() -> GameMaterialPrograms {
    let mut program = group_program();
    program.stages.fragment =
        fragment("@fragment fn fs_group() -> @location(0) vec4<u32> { return vec4<u32>(1u); }");
    group_drawn_with(program)
}

fn assert_group_refusal(refused: Option<&FrameError>) {
    assert!(
        matches!(
            refused,
            Some(FrameError::FeaturePreparation { feature, .. })
                if *feature == "declared instance groups"
        ),
        "the frame refuses the group pipeline by name: {refused:?}"
    );
}

#[test]
fn refused_group_pipeline_fails_the_shadowed_frame_before_its_passes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    forget_executed_passes();
    frame(&mut renderer, &context);
    let drawn = executed_passes();
    assert!(!drawn.is_empty(), "a frame that succeeds draws its passes");
    assert!(
        drawn.contains(&worldrunner_render_post::PassSlot::DeferredGbuffer),
        "the successful group frame must record its G-buffer pass: {drawn:?}"
    );
    renderer
        .scene_mut()
        .set_game_material_programs(&refused_pipeline_programs())
        .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = lit_scheduler(&context);
    forget_executed_passes();
    let result = render_target(&mut renderer, &mut scheduler, &context, &view(), &target);
    assert_eq!(
        executed_passes(),
        Vec::new(),
        "a pass drew in the refused frame"
    );
    assert_group_refusal(match &result {
        Err(ShadowError::Schedule(error)) => Some(error),
        _ => None,
    });
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert!(read_rgba8(&context, &texture).contains(&RED));
}

/// The stock compositor's scene, which draws without shadows.
struct StockScene {
    context: GpuContext,
    renderer: ConfiguredFrameRenderer,
    pipelines: crate::renderer::ScenePipelines,
    gpu: crate::draw::SceneGpu,
    uniform: crate::frame::FrameUniform,
}

impl StockScene {
    fn new() -> Self {
        let context = context();
        let size = [32; 2];
        let format = OffscreenTarget::SCENE_FORMAT;
        let mut settings = RendererConfiguration::new(
            size,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            worldrunner_render_post::ToneMap::Clamp,
        );
        settings.frame = FrameConfig::new(size, format, 1);
        let renderer =
            ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(1 << 26)).unwrap();
        let pipelines = crate::renderer::ScenePipelines::new(
            context.device(),
            crate::renderer::ScenePipelineOptions::new(format, 1),
        )
        .unwrap();
        let scene = super::super::declared_casters::declared_scene_without_declared_placements();
        let mut gpu = crate::test_support::upload_scene(
            context.device(),
            context.submission(),
            &scene,
            &pipelines,
        )
        .unwrap();
        gpu.set_deferred_route(Some(route()));
        let uniform = crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap();
        Self {
            context,
            renderer,
            pipelines,
            gpu,
            uniform,
        }
    }

    fn draw(&mut self) -> Result<(), FrameError> {
        self.encode()?.submit().unwrap().index().unwrap();
        Ok(())
    }

    fn encode(&mut self) -> Result<worldrunner_render_gpu::submission::PreparedFrame, FrameError> {
        let targets = self.renderer.targets();
        let color = AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture())
            .unwrap();
        let depth = AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture())
            .unwrap();
        let device = self.context.device();
        let mut encoder = self.context.submission().begin(device).unwrap();
        self.renderer.encoding().encode_scene(
            device,
            &mut encoder,
            crate::compositor::PrefixScene {
                gpu: &mut self.gpu,
                pipelines: &self.pipelines,
            },
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            self.uniform,
        )?;
        Ok(encoder.finish())
    }

    fn drawn_groups(&self) -> DrawCount {
        self.gpu.statistics().passes.gbuffer_groups
    }
}

/// What a frame that draws the registered group's two instances counts.
const REGISTERED: DrawCount = DrawCount {
    calls: 1,
    instances: 2,
};

#[test]
fn stock_frame_counts_its_groups_only_when_it_is_submitted() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = StockScene::new();
    stock
        .gpu
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    stock.encode().unwrap().cancel();
    assert_eq!(
        stock.drawn_groups(),
        DrawCount::default(),
        "a dropped frame counts nothing"
    );
    stock.draw().unwrap();
    assert_eq!(
        stock.drawn_groups(),
        REGISTERED,
        "the colour pass keeps the count of the G-buffer before it"
    );
    stock
        .gpu
        .set_game_material_programs(&GameMaterialPrograms::default())
        .unwrap();
    stock.encode().unwrap().cancel();
    assert_eq!(
        stock.drawn_groups(),
        REGISTERED,
        "a dropped frame keeps the last submitted count"
    );
    stock.draw().unwrap();
    assert_eq!(
        stock.drawn_groups(),
        DrawCount::default(),
        "a G-buffer without groups counts zero"
    );
}

#[test]
fn stock_frame_without_a_route_clears_the_group_count() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = StockScene::new();
    stock
        .gpu
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    stock.draw().unwrap();
    assert_eq!(stock.drawn_groups(), REGISTERED);
    stock.gpu.set_deferred_route(None);
    stock.draw().unwrap();
    assert_eq!(stock.drawn_groups(), DrawCount::default());
}

#[test]
fn shadowed_frame_without_a_route_clears_the_group_count() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let groups =
        |renderer: &mut ShadowedScene| renderer.scene_mut().statistics().passes.gbuffer_groups;
    assert_eq!(groups(&mut renderer), REGISTERED);
    renderer.scene_mut().set_deferred_route(None);
    frame(&mut renderer, &context);
    assert_eq!(groups(&mut renderer), DrawCount::default());
}

#[test]
fn refused_group_pipeline_fails_the_stock_frame_before_its_passes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = StockScene::new();
    stock
        .gpu
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    forget_executed_passes();
    stock.draw().unwrap();
    let drawn = executed_passes();
    assert!(!drawn.is_empty(), "a frame that succeeds draws its passes");
    assert!(
        drawn.contains(&worldrunner_render_post::PassSlot::DeferredGbuffer),
        "the successful group frame must record its G-buffer pass: {drawn:?}"
    );
    stock
        .gpu
        .set_game_material_programs(&refused_pipeline_programs())
        .unwrap();
    forget_executed_passes();
    let result = stock.draw();
    assert_eq!(
        executed_passes(),
        Vec::new(),
        "a pass drew in the refused frame"
    );
    assert_group_refusal(result.as_ref().err());
    stock
        .gpu
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    stock.draw().unwrap();
    let texture = stock.gpu.gbuffer_texture(0).unwrap();
    assert!(read_rgba8(&stock.context, &texture).contains(&RED));
}

#[test]
fn records_program_reading_set_three_draws_its_instance_data() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut program = group_program();
    let source = "@group(3) @binding(1) var<storage, read> instance_data: array<vec4<f32>>;
struct Output { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> }
@vertex fn vs_group(@location(0) position: vec3<f32>, @location(3) offset: vec4<f32>) -> Output {
    var output: Output;
    output.position = vec4<f32>(position + offset.xyz, 1.0);
    output.colour = instance_data[0];
    return output;
}";
    program.stages.vertex = StageModule {
        source: StageSource::Wgsl(Arc::from(source)),
        entry_point: "vs_group".into(),
        kind: StageKind::Vertex,
    };
    program.instance_stride = 16;
    program.instance_data = [0.2_f32, 0.4, 0.6, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&group_drawn_with(program))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = lit_scheduler(&context);
    let result = render_target(&mut renderer, &mut scheduler, &context, &view(), &target);
    assert!(result.is_ok(), "the group frame encodes: {result:?}");
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert!(read_rgba8(&context, &texture).contains(&[51, 102, 153, 255]));
}

fn group_record_bytes(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .owners()
        .iter()
        .find(|(owner, _)| owner == "declared instance group records")
        .map_or(0, |(_, bytes)| *bytes)
}

/// Prepares a frame that draws the registered group, lets `release` take the registration away,
/// and only then submits the frame.
fn submit_after(release: impl FnOnce(ShadowedScene) -> Option<ShadowedScene>) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = lit_scheduler(&context);
    let color = target.color_attachment();
    let depth = target.depth_attachment();
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let attachments = ColorDepth {
                color: &color,
                depth: &depth,
            };
            renderer.encode_with(&context, &view(), attachments, encoder, &mut scheduler)
        })
        .map_err(PrepareError::into_error)
        .unwrap();
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let kept = release(renderer);
    assert_eq!(group_record_bytes(&context), 64, "the frame retains them");
    let submitted = prepared.submit();
    assert!(
        submitted.is_ok(),
        "the prepared frame still submits: {:?}",
        submitted.err()
    );
    submitted.unwrap().index().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(context.device());
    assert_eq!(group_record_bytes(&context), 64, "not yet completed");
    held.release_after(std::time::Duration::from_millis(10))
        .join()
        .unwrap();
    held.join();
    assert_eq!(group_record_bytes(&context), 0, "completion releases them");
    assert!(read_rgba8(&context, &texture).contains(&RED));
    drop(kept);
}

#[test]
fn prepared_frame_submits_after_its_group_programs_are_replaced() {
    submit_after(|mut renderer| {
        renderer
            .scene_mut()
            .set_game_material_programs(&GameMaterialPrograms::default())
            .unwrap();
        Some(renderer)
    });
}

#[test]
fn prepared_frame_submits_after_its_renderer_is_dropped() {
    submit_after(|renderer| {
        drop(renderer);
        None
    });
}
