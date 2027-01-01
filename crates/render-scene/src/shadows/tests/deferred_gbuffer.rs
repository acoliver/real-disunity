//! The engine G-buffer pass of a deferred route draws the game-declared meshes with the game's
//! G-buffer entry into the route's targets, and a scene without a route plans no such pass.
use super::declared_casters::{declared_scene, declared_scene_with_scale, game_program, programs};
use super::deferred_lighting::lit_route;
use super::fixture::{settings, view};
use super::*;
use crate::draw::DeferredRoute;
use crate::object::{GameMaterialPrograms, GameStageSources};
use crate::shadows::sdsm::{AdoptionPolicy, HostFrame, SdsmSettings};
use std::sync::Arc;
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

mod group_behavior;
mod group_faces;
mod group_frames;
mod group_refusals;
mod group_retained_edits;
mod group_updates;
pub(super) mod groups;
mod refusal;
mod selected_constants;
mod selected_constants_leaving;
mod selected_constants_refusals;
mod selected_constants_routes;
mod selected_constants_uploads;
mod selected_groups;
mod selected_pipelines;
mod selected_pipelines_routes;
mod selected_records;
mod selected_records_active;
mod selected_records_inputs;
mod selected_records_shared;
mod shared_geometry;
mod texture_replacements;
mod uniform_group_contracts;
mod uniform_groups;

/// A deferred-route scene in the offscreen colour format, as the depth-fitted
/// history tests draw it: the fitted host installs its own depth prefix.
fn lit_scene(context: &GpuContext) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    renderer
}

fn lit_scheduler(context: &GpuContext) -> crate::compositor::FrameRenderer {
    crate::compositor::FrameRenderer::new(context.device())
}

struct LitAttachments {
    color: worldrunner_render_post::AttachmentView,
    depth: worldrunner_render_post::AttachmentView,
}

fn lit_attachments(target: &OffscreenTarget) -> LitAttachments {
    LitAttachments {
        color: target.color_attachment(),
        depth: target.depth_attachment(),
    }
}

fn lit_depth_fitted(
    context: &GpuContext,
    scene_view: &SceneView,
    attachments: &LitAttachments,
    capture: bool,
) -> crate::shadows::sdsm::FittedFrame {
    let mut renderer = lit_scene(context);
    renderer
        .set_depth_fitting(
            context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::Interactive {
                    latency_frames: 1,
                    contraction_frames: 0,
                },
                range: super::sdsm::policy(),
            }),
        )
        .unwrap();
    let mut scheduler = lit_scheduler(context);
    scheduler
        .encoding()
        .render_depth_fitted(
            context,
            scene_view,
            crate::compositor::ColorDepth {
                color: &attachments.color,
                depth: &attachments.depth,
            },
            HostFrame {
                source_frame: Some(0),
                same_frame_capture: capture,
                terms: &[],
            },
            &mut renderer,
        )
        .unwrap()
}

#[test]
fn deferred_route_lights_the_first_depth_fitted_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene_view = view();
    let mut target = OffscreenTarget::new(context.device(), scene_view.viewport()).unwrap();
    let attachments = lit_attachments(&target);
    let mut scheduler = lit_scheduler(&context);
    let mut baseline_scene = lit_scene(&context);
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler.encoding().encode_shadowed(
                &context,
                &scene_view,
                crate::compositor::ColorDepth {
                    color: &attachments.color,
                    depth: &attachments.depth,
                },
                encoder,
                &mut baseline_scene,
            )
        })
        .unwrap();
    prepared.submit().unwrap().index().unwrap();
    let baseline = target.read_rgba8(&context).unwrap();
    for capture in [false, true] {
        lit_depth_fitted(&context, &scene_view, &attachments, capture);
        let image = target.read_rgba8(&context).unwrap();
        let lit = image
            .pixels
            .chunks_exact(4)
            .filter(|texel| texel != &[0, 0, 0, 0])
            .count();
        assert!(
            lit > 16,
            "depth-fitted first frame draws {lit} non-black texels (capture: {capture})"
        );
        if !capture {
            // The interactive first frame has no adopted fit, so it draws the
            // declared cascades exactly like the unfitted frame.
            assert_eq!(image.pixels, baseline.pixels);
        }
    }
}
/// The 0.25, 0.6, 0.75 albedo the test program's G-buffer entry writes, in `Rgba8Unorm`.
pub(super) const ALBEDO: [u8; 4] = [64, 153, 191, 255];

pub(super) fn read_rgba8(context: &GpuContext, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    let [width, height] = [texture.width(), texture.height()];
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("G-buffer readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    // The lane submits on its own thread; the buffer is mapped only once the copy is submitted.
    encoder.finish().submit().unwrap().index().unwrap();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap();
    (0..height)
        .flat_map(|y| {
            let start = (y * row) as usize;
            bytes[start..start + (width * 4) as usize]
                .chunks_exact(4)
                .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn route() -> DeferredRoute {
    DeferredRoute::new(vec![("albedo", wgpu::TextureFormat::Rgba8Unorm)])
}

#[test]
fn shadowed_route_game_target_uses_one_texture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let mut scheduler = lit_scheduler(&context);
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    crate::compositor::GamePasses::new()
        .with(super::sdsm::route_writer())
        .install(&mut scheduler, &context, None)
        .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let game = scheduler.game_targets().texture("albedo").unwrap();
    let route = renderer.scene_mut().route_texture("albedo").unwrap();
    assert!(scheduler.game_targets().is_route_target("albedo"));
    assert_eq!(game, route);
}

pub(super) fn frame(renderer: &mut ShadowedScene, context: &GpuContext) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target).unwrap();
}

#[test]
fn retain_declared_route_from_keeps_texture_identity() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut previous = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    previous.set_game_material_programs(&programs(0)).unwrap();
    previous.set_deferred_route(Some(route()));
    let mut passes = Vec::new();
    let mut views = Vec::new();
    let mut declaration = worldrunner_render_post::FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    previous
        .plan_gbuffer(
            context.device(),
            [8, 8],
            &mut passes,
            &mut views,
            &mut declaration,
        )
        .unwrap();
    let before = previous.route_texture("albedo").unwrap();
    let mut next = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    next.retain_declared_route_from(&previous).unwrap();
    let mut passes = Vec::new();
    let mut views = Vec::new();
    let mut declaration = worldrunner_render_post::FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    next.plan_gbuffer(
        context.device(),
        [8, 8],
        &mut passes,
        &mut views,
        &mut declaration,
    )
    .unwrap();
    let after = next.route_texture("albedo").unwrap();
    assert_eq!(before, after, "a retained route keeps its planned texture");
    assert_eq!(
        next.route_handle()
            .unwrap()
            .view("albedo")
            .unwrap()
            .texture(),
        &before,
        "a handle over the retained slot sees the same texture"
    );
}

#[test]
fn declared_meshes_draw_into_the_engine_gbuffer_with_the_game_entry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("the route's albedo target");
    assert_eq!(
        [albedo.width(), albedo.height()],
        [view().viewport().width, view().viewport().height]
    );
    let texels = read_rgba8(&context, &albedo);
    let drawn = texels.iter().filter(|&&texel| texel == ALBEDO).count();
    assert!(drawn > 16, "the declared quad covers {drawn} texels");
    assert_eq!(texels[0], [0; 4]);
    assert_eq!(
        drawn + texels.iter().filter(|&&texel| texel == [0; 4]).count(),
        texels.len()
    );
}

#[test]
fn declared_slot_variant_uses_its_independent_fragment_module() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut base = game_program(0);
    let alternate = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@fragment fn fs_alt() -> @location(0) vec4<f32> { return vec4<f32>(25.0 / 255.0, 229.0 / 255.0, 0.2, 1.0); }",
        )),
        entry_point: "fs_alt".into(),
        kind: StageKind::Fragment,
    };
    let vertex = base.stages.vertex.clone();
    base = base.with_slot_variant(1, GameStageSources::new(vertex, alternate, None));
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(base);

    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let texels = read_rgba8(&context, &albedo);
    let alternate = [25, 229, 51, 255];
    assert!(
        texels.iter().filter(|&&texel| texel == alternate).count() > 16,
        "selected material slot did not use its fragment module: {:?}",
        texels
            .iter()
            .filter(|&&texel| texel != [0; 4])
            .take(8)
            .collect::<Vec<_>>()
    );
}

fn two_block_frame_program() -> crate::object::GameMaterialProgram {
    use crate::object::game_material::FrameConstantBlock;
    use crate::object::{GameImportSource, GameMaterialImports};
    let semantic =
        worldrunner_render_program::binding::EngineSemantic::named("game.frame_constants");
    let mut program = game_program(0);
    program.frame_constants = vec![
        FrameConstantBlock {
            index: 0,
            bytes: 16,
        },
        FrameConstantBlock {
            index: 1,
            bytes: 16,
        },
    ];
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::FrameConstants(1));
    program = program.with_imports(1, imports);
    program.material_layout = worldrunner_render_program::binding::ResourceLayout::new(vec![
        worldrunner_render_program::binding::ResourceBinding {
            at: worldrunner_render_program::binding::BindingAddress { set: 1, binding: 0 },
            source: worldrunner_render_program::binding::BindingSource::Engine(semantic),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: worldrunner_render_program::binding::ResourceKind::Uniform { min_size: 16 },
        },
    ]);
    let fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(1) @binding(0) var<uniform> frame: vec4<f32>; @fragment fn fs_game() -> @location(0) vec4<f32> { return frame; }",
        )),
        entry_point: "fs_game".into(),
        kind: StageKind::Fragment,
    };
    let vertex = program.stages.vertex.clone();
    program.with_slot_variant(1, GameStageSources::new(vertex, fragment, None))
}

#[test]
fn rendered_fragment_reads_only_the_second_declared_frame_block() {
    use crate::object::GameMaterialInputUpdate;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(two_block_frame_program());
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let initial = read_rgba8(&context, &texture);
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 1,
                bytes: Arc::from(
                    [0.0_f32, 1.0, 0.0, 1.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
            }],
        )
        .unwrap();
    frame(&mut renderer, &context);
    let green = [0, 255, 0, 255];
    let second = read_rgba8(&context, &texture);
    assert_ne!(initial, second, "block one changes the fragment output");
    assert!(second.iter().filter(|&&pixel| pixel == green).count() > 16);
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: Arc::from(
                    [1.0_f32, 0.0, 0.0, 1.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
            }],
        )
        .unwrap();
    frame(&mut renderer, &context);
    assert_eq!(
        second,
        read_rgba8(&context, &texture),
        "block zero is not read by the fragment"
    );
}

fn three_declared_slots_scene() -> RenderScene {
    let source = declared_scene();
    let geometry = SceneGeometry::new(
        source.geometry().meshes().to_vec(),
        vec![
            super::fixture::object([-600, 0, 1_000], 1, 1),
            super::fixture::object([0, 0, 1_000], 1, 2),
            super::fixture::object([600, 0, 1_000], 1, 3),
        ],
    )
    .and_then(|geometry| {
        geometry.with_declared_formats(source.geometry().declared_formats().to_vec())
    })
    .unwrap();
    let resources = SceneResources::new(
        source.resources().textures().to_vec(),
        vec![
            source.resources().materials()[0],
            source.resources().materials()[1],
            source.resources().materials()[1],
            source.resources().materials()[1],
        ],
    )
    .unwrap();
    RenderScene::new(SceneParts {
        resources,
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn three_declared_slot_program() -> crate::object::GameMaterialProgram {
    let mut program = game_program(0);
    let vertex = program.stages.vertex.clone();
    let fragment_a = "struct VertexOutput { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32>, } @fragment fn fs_a(input: VertexOutput) -> @location(0) vec4<f32> { return vec4<f32>(229.0 / 255.0, 25.0 / 255.0, 0.2, 1.0); }";
    let fragment_b = "struct VertexOutput { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32>, } @fragment fn fs_b(input: VertexOutput) -> @location(0) vec4<f32> { return vec4<f32>(25.0 / 255.0, 0.2, 229.0 / 255.0, 1.0); }";
    for (slot, source, entry) in [
        (1, fragment_a, "fs_a"),
        (2, fragment_b, "fs_b"),
        (3, fragment_a, "fs_a"),
    ] {
        program = program.with_slot_variant(
            slot,
            GameStageSources::new(
                vertex.clone(),
                StageModule {
                    source: StageSource::Wgsl(Arc::from(source.to_owned())),
                    entry_point: entry.into(),
                    kind: StageKind::Fragment,
                },
                None,
            ),
        );
    }
    program
}

#[test]
fn declared_slots_share_a_program_only_when_their_stage_content_matches() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(three_declared_slot_program());
    let mut renderer = shadowed(&context, &three_declared_slots_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let texels = read_rgba8(&context, &albedo);
    let colour_a = [229, 25, 51, 255];
    let colour_b = [25, 51, 229, 255];
    let width = albedo.width() as usize;
    assert!(texels.iter().filter(|&&pixel| pixel == colour_a).count() > 32);
    assert!(texels.iter().filter(|&&pixel| pixel == colour_b).count() > 16);
    assert!(
        texels
            .iter()
            .enumerate()
            .any(|(i, pixel)| i % width < width / 2 && *pixel == colour_a)
    );
    assert!(
        texels
            .iter()
            .enumerate()
            .any(|(i, pixel)| i % width > width / 2 && *pixel == colour_a)
    );
    assert!(texels.iter().enumerate().any(|(i, pixel)| {
        let x = i % width;
        (width / 3..2 * width / 3).contains(&x) && *pixel == colour_b
    }));
    let counts = renderer.scene_mut().declared_program_counts(0);
    assert!(!counts.is_empty());
    assert!(
        counts.iter().all(|&count| count == 2),
        "program counts: {counts:?}"
    );
}

#[test]
fn gbuffer_unpack_restores_the_stored_position_scale() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |scene| {
        let mut renderer = shadowed(&context, &scene, settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs(0))
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let plain = capture(declared_scene());
    let packed = capture(declared_scene_with_scale(4.0));
    assert_eq!(packed, plain, "unpack restores the same G-buffer texels");
}

#[test]
fn a_scene_without_a_route_has_no_gbuffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    frame(&mut renderer, &context);
    assert!(renderer.scene_mut().gbuffer_texture(0).is_none());
}

/// The G-buffer entry reads the placement's own game record: the declared quad is object 1, so
/// changing record 1 changes its texels, and changing record 0 (the ground's) does not.
#[test]
fn a_declared_placement_reads_its_own_game_record() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |records: [[f32; 4]; 3]| {
        let mut program = super::declared_casters::game_program(0);
        program.instance_data = records
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
            .into();
        let mut programs = crate::object::GameMaterialPrograms::default();
        programs.register(program);
        let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs)
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let quad = [1.0, 0.0, 0.0, 1.0];
    let red = capture([[0.0; 4], quad, [0.0; 4]]);
    assert!(red.iter().filter(|&&t| t == [255, 0, 0, 255]).count() > 16);
    let ground_changed = capture([[0.0, 1.0, 0.0, 1.0], quad, [0.0; 4]]);
    assert_eq!(ground_changed, red, "record 0 belongs to the ground");
}

#[test]
fn deferred_gbuffer_targets_refuse_when_the_census_has_no_room() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let census = context.submission().census().clone();
    let resident_targets = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    let held = u64::try_from(census.snapshot().total()).unwrap();
    let viewport = view().viewport();
    let albedo_bytes = u64::from(viewport.width) * u64::from(viewport.height) * 4;
    census.set_capacity(held + albedo_bytes + 1);

    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &target)
        .expect_err("the deferred targets exceed the remaining census capacity");

    let message = error.to_string();
    assert!(message.contains("deferred G-buffer depth"), "{message}");
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget),
        resident_targets,
        "a refused route leaves no G-buffer target resident"
    );
}

fn resident_texture_program(texture: u32) -> crate::object::GameMaterialProgram {
    use crate::object::{GameImportSource, GameMaterialImports};
    use worldrunner_render_program::binding::{
        BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind,
        ResourceLayout,
    };
    let semantic = EngineSemantic::named("game.resident_albedo");
    let mut imports = GameMaterialImports::default();
    imports.insert(
        semantic.clone(),
        GameImportSource::ResidentTexture(TextureHandle::from_raw(texture)),
    );
    let mut program = game_program(0).with_imports(1, imports);
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Texture {
            dimension: wgpu::TextureViewDimension::D2,
            sample: wgpu::TextureSampleType::Float { filterable: false },
            multisampled: false,
        },
    }]);
    program.stages.fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(1) @binding(0) var albedo: texture_2d<f32>; @fragment fn fs_game() -> @location(0) vec4<f32> { return textureLoad(albedo, vec2<i32>(0, 0), 0); }",
        )),
        entry_point: "fs_game".into(),
        kind: StageKind::Fragment,
    };
    program
}

fn register_texture_program(texture: u32) -> GameMaterialPrograms {
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(resident_texture_program(texture));
    registrations
}

/// Checks that the fixture's grey texture was drawn and returns the colour it was stored as. Its
/// sRGB 220 texels decode to 182.502 of 255, which a GPU may store as 182 or 183.
fn assert_fixture_grey(texels: &[[u8; 4]]) -> [u8; 4] {
    let [low, high] = [182, 183].map(|grey| [grey, grey, grey, 255]);
    let colour = if texels.contains(&low) { low } else { high };
    assert_drawn_colour(texels, colour);
    colour
}

fn assert_drawn_colour(texels: &[[u8; 4]], colour: [u8; 4]) {
    let drawn = texels.iter().filter(|&&pixel| pixel == colour).count();
    let samples = texels
        .iter()
        .copied()
        .filter(|&pixel| pixel != [0; 4])
        .take(8)
        .collect::<Vec<_>>();
    assert!(
        drawn > 16,
        "expected colour {colour:?}, drew {drawn} texels; samples {samples:?}"
    );
}

#[test]
fn import_only_material_draws_its_declared_object_record() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut program = super::declared_casters::import_only_program(0);
    program.instance_data = [[0.0_f32; 4], [1.0, 0.0, 0.0, 1.0], [0.0; 4]]
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(program);
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert_drawn_colour(&read_rgba8(&context, &albedo), [255, 0, 0, 255]);
}
