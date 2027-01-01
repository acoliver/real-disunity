//! A mesh level in a game-declared vertex format casts into the directional map with the game's
//! material program, as the same geometry in the engine format does.
use super::fixture::{effects, scene, settings, view};
use super::refresh::depth_layers;
use super::*;
use crate::object::{GameMaterialProgram, GameMaterialPrograms, GameStageSources};
use std::collections::BTreeMap;
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};
use worldrunner_render_program::runtime::{Import, ImportTable};

/// Places the declared position with the engine instance stream and projects it with the frame
/// the caster pass lends at set 0, which holds the cascade's view-projection.
const GAME_WGSL: &str = "
struct Frame { view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> frame: Frame;
@group(3) @binding(0) var<uniform> declared_unpack: vec4<f32>;
struct Record { colour: vec4<f32> }
@group(3) @binding(1) var<storage, read> instance_data: array<Record>;
@vertex fn vs_game(
    @location(0) position: vec3<f32>,
    @location(9) object: vec4<u32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
) -> VertexOutput {
    let unpacked = position * declared_unpack.xyz;
    let world = c0.xyz * unpacked.x + c1.xyz * unpacked.y + c2.xyz * unpacked.z + c3.xyz;
    var output: VertexOutput;
    output.position = frame.view_projection * vec4<f32>(world, 1.0);
    output.colour = instance_data[object.x].colour;
    return output;
}
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
}
@fragment fn fs_gbuffer(input: VertexOutput) -> @location(0) vec4<f32> { return input.colour; }

@fragment fn fs_caster_masked(input: VertexOutput) {
    if (input.position.x < 256.0) { discard; }
}
";

pub(super) fn position_format() -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }
}

/// The fixture's 0.6 m caster quad, in metres, in the 12-byte position format.
fn declared_quad(scale: f32) -> SceneMesh {
    declared_quad_format(scale, 0)
}

fn declared_quad_format(scale: f32, format: u16) -> SceneMesh {
    let half = 0.3_f32;
    let corners = [
        [-half, -half, 0.0],
        [half, -half, 0.0],
        [half, half, 0.0],
        [-half, half, 0.0],
    ];
    let bytes: Vec<u8> = corners
        .iter()
        .flatten()
        .flat_map(|value: &f32| (value / scale).to_le_bytes())
        .collect();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(format),
            bytes: bytes.into(),
            unpack: Some([scale, scale, scale, 1.0]),
        },
        vec![0, 1, 2, 0, 2, 3].into(),
        ([-300, -300, 0], [300, 300, 0]),
    );
    SceneMesh::new(vec![lod]).unwrap()
}

/// The fixture scene with its caster quad replaced by the declared one.
pub(super) fn declared_scene() -> RenderScene {
    declared_scene_with_scale(1.0)
}

/// Adds an ordinary Engine-stream declared quad alongside a separate group format.
pub(super) fn declared_scene_with_engine_stream_placement() -> RenderScene {
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let geometry = SceneGeometry::new(
        vec![
            super::fixture::quad(3_000),
            declared_quad_format(1.0, 1),
            declared_quad_format(1.0, 0),
        ],
        vec![
            super::fixture::object([0, 0, 0], 0, 0),
            super::fixture::object([600, 0, 1_000], 1, 1),
        ],
    )
    .and_then(|geometry| geometry.with_declared_formats(vec![position_format(), position_format()]))
    .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

/// Keeps the declared mesh available to group draws without placing it as an ordinary object.
pub(super) fn declared_scene_without_declared_placements() -> RenderScene {
    let source = declared_scene();
    let objects = source
        .geometry()
        .objects()
        .iter()
        .filter(|object| object.mesh().raw() == 0)
        .copied()
        .collect();
    let geometry = SceneGeometry::new(source.geometry().meshes().to_vec(), objects)
        .and_then(|geometry| geometry.with_declared_formats(vec![position_format()]))
        .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

pub(super) fn declared_scene_with_scale(scale: f32) -> RenderScene {
    let engine = scene(&[[0, 0, 1_000]], 600_000, None);
    let objects = vec![
        super::fixture::object([0, 0, 0], 0, 0),
        super::fixture::object([0, 0, 1_000], 1, 1),
    ];
    let geometry = SceneGeometry::new(
        vec![super::fixture::quad(3_000), declared_quad(scale)],
        objects,
    )
    .and_then(|geometry| geometry.with_declared_formats(vec![position_format()]))
    .unwrap();
    RenderScene::new(SceneParts {
        resources: engine.resources().clone(),
        geometry,
        terrain: None,
        effects: Some(effects(600_000)),
    })
    .unwrap()
}

pub(super) fn masked_declared_scene() -> RenderScene {
    let source = scene(&[[0, 0, 1_000]], 600_000, Some([255, 0, 255, 0]));
    let geometry = SceneGeometry::new(
        vec![super::fixture::quad(3_000), declared_quad(1.0)],
        source.geometry().objects().to_vec(),
    )
    .and_then(|geometry| geometry.with_declared_formats(vec![position_format()]))
    .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

pub(super) fn game_program(format_id: u16) -> GameMaterialProgram {
    GameMaterialProgram {
        format_id,
        choice: 0,
        stages: crate::object::GameStageSources::new(
            worldrunner_render_program::module::StageModule {
                source: StageSource::Wgsl(Arc::from(GAME_WGSL)),
                entry_point: "vs_game".into(),
                kind: worldrunner_render_program::module::StageKind::Vertex,
            },
            worldrunner_render_program::module::StageModule {
                source: StageSource::Wgsl(Arc::from(GAME_WGSL)),
                entry_point: "fs_gbuffer".into(),
                kind: worldrunner_render_program::module::StageKind::Fragment,
            },
            Some(worldrunner_render_program::module::StageModule {
                source: StageSource::Wgsl(Arc::from(GAME_WGSL)),
                entry_point: "fs_caster_masked".into(),
                kind: worldrunner_render_program::module::StageKind::Fragment,
            }),
        ),
        gbuffer_cull: crate::object::GameCullMode::Material,
        material_layout: ResourceLayout::default(),
        materials: BTreeMap::from([(1, ImportTable::default())]),
        instance_stride: 48,
        instance_data: Arc::from(
            [[0.0_f32; 4], [0.25, 0.6, 0.75, 1.0], [0.25, 0.6, 0.75, 1.0]]
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
        caster_displacement: 0.0,
        skinned: false,
        slot_variants: BTreeMap::new(),
        imports: BTreeMap::new(),
        frame_constants: Vec::new(),
        streams: crate::object::InstanceStreams::Engine,
        vertex_attributes: None,
    }
}

pub(super) fn programs(format_id: u16) -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(game_program(format_id));
    programs
}

pub(super) fn colored_programs(format_id: u16) -> GameMaterialPrograms {
    let mut program = game_program(format_id);
    program.instance_data = Arc::from(
        [[0.25_f32, 0.6, 0.75, 1.0]; 3]
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
}

/// The depth layers of one shadowed frame of `source`, with `programs` registered first.
pub(super) fn cast(
    context: &GpuContext,
    source: &RenderScene,
    programs: Option<GameMaterialPrograms>,
) -> Vec<Vec<f32>> {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    if let Some(programs) = programs {
        renderer
            .scene_mut()
            .set_game_material_programs(&programs)
            .unwrap();
    }
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    depth_layers(context, &renderer)
}

fn cast_indirect(context: &GpuContext, source: &RenderScene) -> (Vec<Vec<f32>>, bool) {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_indirect_draws_for_test(true);
    let _ = crate::draw::SceneGpu::take_declared_indirect_draw_for_test();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    let declared_draw_was_indirect = crate::draw::SceneGpu::take_declared_indirect_draw_for_test();
    (depth_layers(context, &renderer), declared_draw_was_indirect)
}
pub(super) fn largest_difference(a: &[Vec<f32>], b: &[Vec<f32>]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

#[test]
fn a_declared_caster_draws_the_depth_of_the_same_engine_geometry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let engine = cast(&context, &scene(&[[0, 0, 1_000]], 600_000, None), None);
    let declared = cast(&context, &declared_scene(), Some(programs(0)));
    let unregistered = cast(&context, &declared_scene(), None);
    assert!(
        largest_difference(&engine, &declared) < 1e-4,
        "declared caster depth differs by {}",
        largest_difference(&engine, &declared)
    );
    // Without the game's program nothing draws the declared level, so its shadow is missing.
    assert!(largest_difference(&engine, &unregistered) > 1e-3);
}

#[test]
fn slot_one_declared_caster_uses_its_variant_through_the_cascade() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = game_program(0);
    let alternate_vertex = StageModule {
        source: StageSource::Wgsl(Arc::from(GAME_WGSL.replace(
            "let world = c0.xyz * unpacked.x + c1.xyz * unpacked.y + c2.xyz * unpacked.z + c3.xyz;",
            "let world = c0.xyz * unpacked.x + c1.xyz * unpacked.y + c2.xyz * unpacked.z + c3.xyz + vec3<f32>(0.0, 0.0, 0.5);",
        ))),
        entry_point: "vs_game".into(),
        kind: StageKind::Vertex,
    };
    let alternate = GameStageSources::new(
        alternate_vertex,
        base.stages.fragment.clone(),
        base.stages.masked_caster.clone(),
    );
    let variant = base.clone().with_slot_variant(1, alternate);
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(variant);

    let default_depth = cast(&context, &declared_scene(), Some(programs(0)));
    let variant_depth = cast(&context, &declared_scene(), Some(registrations));
    assert!(
        largest_difference(&default_depth, &variant_depth) > 1e-3,
        "slot 1's declared vertex variant did not change cascade caster depth"
    );
}

#[test]
fn declared_caster_unpack_restores_the_stored_position_scale() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let plain = cast(&context, &declared_scene(), Some(programs(0)));
    let packed = cast(&context, &declared_scene_with_scale(4.0), Some(programs(0)));
    assert!(
        largest_difference(&plain, &packed) < 1e-4,
        "unpack changed caster depth by {}",
        largest_difference(&plain, &packed)
    );
}

#[test]
fn indirect_declared_caster_draws_the_same_shadow_depth_as_the_direct_path() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let direct = cast(&context, &declared_scene(), Some(programs(0)));
    let missing = cast(&context, &declared_scene(), None);
    let (indirect, declared_draw_was_indirect) = cast_indirect(&context, &declared_scene());
    assert!(
        declared_draw_was_indirect,
        "the declared caster did not draw through an indirect argument record"
    );
    assert!(
        largest_difference(&direct, &missing) > 1e-3,
        "direct path did not draw the declared caster"
    );
    assert!(
        largest_difference(&direct, &indirect) < 1e-4,
        "indirect declared caster depth differs by {}",
        largest_difference(&direct, &indirect)
    );
}

#[test]
fn whole_masked_declared_caster_discards_cutout_texels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = masked_declared_scene();
    let masked = cast(&context, &source, Some(programs(0)));
    let opaque = cast(&context, &declared_scene(), Some(programs(0)));
    let missing = cast(&context, &source, None);
    let masked_layer = masked.first().expect("a shadow cascade is present");
    let opaque_layer = opaque.first().expect("an opaque cascade is present");
    let missing_layer = missing
        .first()
        .expect("a missing-caster cascade is present");
    let pair = (0..512).find_map(|y| {
        let left = (0..256).find(|&x| {
            let index = y * 512 + x;
            (opaque_layer[index] - missing_layer[index]).abs() > 1e-3
        })?;
        let right = (256..512).find(|&x| {
            let index = y * 512 + x;
            (opaque_layer[index] - missing_layer[index]).abs() > 1e-3
        })?;
        Some((y * 512 + left, y * 512 + right))
    });
    let (discarded_index, kept_index) = pair.expect("caster footprint crosses x = 256");
    let discarded = masked_layer[discarded_index];
    let kept = masked_layer[kept_index];
    assert!(
        (discarded - missing_layer[discarded_index]).abs() < 1e-6,
        "masked declared caster changed a cut-out texel: {discarded}"
    );
    assert!(
        (kept - opaque_layer[kept_index]).abs() < 1e-6,
        "masked declared caster differs from the opaque caster at a kept texel: {kept} vs {}",
        opaque_layer[kept_index]
    );
}

#[test]
fn a_program_for_a_format_the_scene_does_not_declare_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let refused = renderer
        .scene_mut()
        .set_game_material_programs(&programs(7))
        .unwrap_err();
    assert!(refused.to_string().contains('7'), "{refused}");
}

/// A game program that displaces its casters' vertices widens the bounds the caster cull keeps
/// them by, for the materials it draws and no other, until another registration replaces it.
#[test]
fn a_game_caster_displacement_widens_the_reach_of_its_materials() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let before = [0, 1].map(|material| renderer.scene_mut().wind_extent(material));
    let mut displaced = game_program(0);
    displaced.caster_displacement = 2.0;
    displaced.materials.insert(1, ImportTable::default());
    let mut programs = GameMaterialPrograms::default();
    programs.register(displaced);
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    assert_eq!(renderer.scene_mut().wind_extent(0), before[0]);
    assert_eq!(
        renderer.scene_mut().wind_extent(1),
        before[1].max(glam::Vec3::splat(2.0))
    );
    renderer
        .scene_mut()
        .set_game_material_programs(&programs_for(0))
        .unwrap();
    assert_eq!(renderer.scene_mut().wind_extent(1), before[1]);
}

fn programs_for(format_id: u16) -> GameMaterialPrograms {
    programs(format_id)
}

/// The pass whose stage of the set-1 program reads the material's uniform, which gives that
/// pass's program a set 1.
#[derive(Clone, Copy)]
pub(super) enum TintedPass {
    Gbuffer,
    Casters,
}

fn set1_source(reads: TintedPass) -> (String, wgpu::ShaderStages) {
    let (line, tinted, stage) = match reads {
        TintedPass::Gbuffer => (
            "@fragment fn fs_gbuffer(input: VertexOutput) -> @location(0) vec4<f32> { return input.colour; }",
            "@fragment fn fs_gbuffer(input: VertexOutput) -> @location(0) vec4<f32> { return input.colour * material.tint; }",
            wgpu::ShaderStages::FRAGMENT,
        ),
        TintedPass::Casters => (
            "let unpacked = position * declared_unpack.xyz;",
            "let unpacked = position * declared_unpack.xyz * material.tint.xyz;",
            wgpu::ShaderStages::VERTEX,
        ),
    };
    assert!(
        GAME_WGSL.contains(line),
        "the fixture shader holds the line"
    );
    let uniform = "struct Material { tint: vec4<f32> }\n@group(1) @binding(0) var<uniform> material: Material;\n";
    (
        format!("{uniform}{}", GAME_WGSL.replace(line, tinted)),
        stage,
    )
}

/// The game program with a material uniform of ones, imported for material 1 when `has_import`.
pub(super) fn set1_program(
    context: &GpuContext,
    reads: TintedPass,
    has_import: bool,
) -> GameMaterialProgram {
    use wgpu::util::DeviceExt;
    let mut program = game_program(0);
    let (source, visibility) = set1_source(reads);
    let source = StageSource::Wgsl(Arc::from(source));
    let stages = &mut program.stages;
    for stage in [&mut stages.vertex, &mut stages.fragment]
        .into_iter()
        .chain(&mut stages.masked_caster)
    {
        stage.source = source.clone();
    }
    let semantic = EngineSemantic::named("declared-test.tint");
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic.clone()),
        visibility,
        kind: ResourceKind::Uniform { min_size: 16 },
    }]);
    program.materials.clear();
    if has_import {
        let ones: Vec<u8> = [1.0_f32; 4]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let buffer = context
            .device()
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("declared test material tint"),
                contents: &ones,
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let table = ImportTable::new().with(Import::buffer(semantic, buffer));
        program.materials.insert(1, table);
    }
    program
}

pub(super) fn register_set1_program(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    reads: TintedPass,
    has_import: bool,
) {
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(set1_program(context, reads, has_import));
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
}

pub(super) fn expected_missing_import(
    feature: &'static str,
) -> worldrunner_render_post::FrameError {
    let error = worldrunner_render_program::error::ProgramError::UnsupportedState {
        what: "a game material program has no set-1 imports for this material",
    };
    worldrunner_render_post::FrameError::FeaturePreparation {
        feature,
        reason: error.to_string(),
    }
}

/// One frame of `renderer`, with the frame's own error: `ShadowError` has no equality.
pub(super) fn scheduled_frame(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
) -> Result<(), worldrunner_render_post::FrameError> {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(renderer, scheduler, context, &view(), &target).map_err(|error| match error {
        ShadowError::Schedule(error) => error,
        other => panic!("the frame failed outside its schedule: {other}"),
    })
}

fn gbuffer_texels(context: &GpuContext, renderer: &mut ShadowedScene) -> Vec<[u8; 4]> {
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    super::deferred_gbuffer::read_rgba8(context, &albedo)
}

/// A renderer of the declared quad with the set-1 program for `reads` registered.
pub(super) fn set1_renderer(
    context: &GpuContext,
    reads: TintedPass,
    has_import: bool,
) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    register_set1_program(&mut renderer, context, reads, has_import);
    if matches!(reads, TintedPass::Gbuffer) {
        renderer
            .scene_mut()
            .set_deferred_route(Some(super::deferred_gbuffer::route()));
    }
    renderer
}

#[test]
fn a_failed_gbuffer_frame_returns_its_error_and_the_next_frame_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = set1_renderer(&context, TintedPass::Gbuffer, false);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    assert_eq!(
        scheduled_frame(&mut renderer, &mut scheduler, &context),
        Err(expected_missing_import("objects")),
    );

    register_set1_program(&mut renderer, &context, TintedPass::Gbuffer, true);
    scheduled_frame(&mut renderer, &mut scheduler, &context).unwrap();
    let recovered = gbuffer_texels(&context, &mut renderer);

    let mut unfailed = set1_renderer(&context, TintedPass::Gbuffer, true);
    let mut fresh = crate::compositor::FrameRenderer::new(context.device());
    scheduled_frame(&mut unfailed, &mut fresh, &context).unwrap();
    assert_eq!(recovered, gbuffer_texels(&context, &mut unfailed));
    let drawn = recovered
        .iter()
        .filter(|&&texel| texel == super::deferred_gbuffer::ALBEDO)
        .count();
    assert!(drawn > 16, "the declared quad covers {drawn} texels");
}

#[test]
fn a_failed_caster_frame_returns_its_error_and_the_next_frame_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = set1_renderer(&context, TintedPass::Casters, false);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    assert_eq!(
        scheduled_frame(&mut renderer, &mut scheduler, &context),
        Err(expected_missing_import("objects")),
    );

    register_set1_program(&mut renderer, &context, TintedPass::Casters, true);
    scheduled_frame(&mut renderer, &mut scheduler, &context).unwrap();
    let recovered = depth_layers(&context, &renderer);

    let mut unfailed = set1_renderer(&context, TintedPass::Casters, true);
    let mut fresh = crate::compositor::FrameRenderer::new(context.device());
    scheduled_frame(&mut unfailed, &mut fresh, &context).unwrap();
    assert_eq!(recovered, depth_layers(&context, &unfailed));
    let without_the_quad = cast(&context, &declared_scene(), None);
    assert!(
        largest_difference(&recovered, &without_the_quad) > 1e-3,
        "the declared quad cast no shadow"
    );
}

/// `game_program` with material 1 bound through `imports` instead of `materials`.
pub(super) fn import_only_program(format_id: u16) -> GameMaterialProgram {
    let mut program = game_program(format_id);
    program.materials.clear();
    program
        .imports
        .insert(1, crate::object::GameMaterialImports::default());
    program
}

#[test]
fn an_import_only_material_gets_the_caster_displacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let before = renderer.scene_mut().wind_extent(1);
    let mut program = import_only_program(0);
    program.caster_displacement = 2.0;
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(program);
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    assert_eq!(
        renderer.scene_mut().wind_extent(1),
        before.max(glam::Vec3::splat(2.0)),
        "import-only material reach"
    );
}

/// A material declared through both binding maps keeps its displacement result once.
#[test]
fn a_material_in_both_game_binding_maps_keeps_one_displacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let before = renderer.scene_mut().wind_extent(1);
    let mut program = game_program(0);
    program.caster_displacement = 2.0;
    program.materials.insert(1, ImportTable::default());
    program
        .imports
        .insert(1, crate::object::GameMaterialImports::default());
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(program);
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap();
    assert_eq!(
        renderer.scene_mut().wind_extent(1),
        before.max(glam::Vec3::splat(2.0))
    );
}

fn declared_foliage_scene() -> RenderScene {
    use worldrunner_render_plan::SceneFoliageWindShape;
    let source = declared_scene();
    let objects = source
        .geometry()
        .objects()
        .iter()
        .map(|object| {
            if object.material().raw() == 1 {
                object.with_foliage_wind_shape(
                    SceneFoliageWindShape::new([1700, 650], 2_500_000).unwrap(),
                )
            } else {
                *object
            }
        })
        .collect();
    let geometry = SceneGeometry::new(source.geometry().meshes().to_vec(), objects)
        .and_then(|geometry| {
            geometry.with_declared_formats(source.geometry().declared_formats().to_vec())
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn import_only_foliage_refusal_keeps_the_installed_program() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_foliage_scene(), settings()).unwrap();
    let mut original_program = game_program(0);
    original_program.materials.clear();
    original_program.materials.insert(0, ImportTable::default());
    let mut original = GameMaterialPrograms::default();
    original.register(original_program);
    renderer
        .scene_mut()
        .set_game_material_programs(&original)
        .unwrap();
    let before = renderer.scene_mut().declared_program_counts(0);
    let mut registrations = GameMaterialPrograms::default();
    registrations.register(import_only_program(0));
    let error = renderer
        .scene_mut()
        .set_game_material_programs(&registrations)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "declared game material programs cannot be registered for a scene with engine foliage"
    );
    assert_eq!(
        renderer.scene_mut().declared_program_counts(0),
        before,
        "refusal retains installed programs"
    );
}
