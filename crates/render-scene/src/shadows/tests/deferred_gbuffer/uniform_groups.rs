//! Selected uniform groups draw from their own per-group set-one binding.
use super::*;
use crate::draw::{DeclaredFrame, DeclaredFrameSource, DeclaredFrameView};
use crate::object::{GameMaterialPrograms, GroupData, GroupDraw, InstanceGroup};
use parking_lot::Mutex;
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};

mod foliage;

pub(super) const SEMANTIC: &str = "test.selected_uniform";
pub(super) const RED: [u8; 4] = [255, 0, 0, 255];
pub(super) const GREEN: [u8; 4] = [0, 255, 0, 255];
pub(super) const BLUE: [u8; 4] = [0, 0, 255, 255];
pub(super) const YELLOW: [u8; 4] = [255, 255, 0, 255];

pub(super) struct Selected(pub(super) Arc<Mutex<DeclaredFrame>>);

impl DeclaredFrameSource for Selected {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        Ok(self.0.lock().clone())
    }
}

pub(super) fn program(choice: u16) -> crate::object::GameMaterialProgram {
    let mut program = super::declared_casters::game_program(0).with_choice(choice);
    let semantic = EngineSemantic::named(SEMANTIC);
    let colour = if choice == 0 {
        "selected.colour"
    } else {
        "vec4<f32>(selected.colour.g, selected.colour.r, selected.colour.b, selected.colour.a)"
    };
    program.streams = crate::object::InstanceStreams::VertexOnly;
    program.vertex_attributes = Some(vec![worldrunner_render_plan::DeclaredAttribute {
        location: 0,
        offset: 0,
        format: worldrunner_render_plan::AttributeFormat::Float32x3,
    }]);
    program.stages.vertex = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "struct Group { offset: vec2<f32>, colour: vec4<f32>, }; @group(1) @binding(0) var<uniform> selected: Group; @vertex fn vs_selected(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(position.xy + selected.offset, position.z, 1.0); }",
        )),
        entry_point: "vs_selected".into(),
        kind: StageKind::Vertex,
    };
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic),
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 32 },
    }]);
    program.stages.fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(format!(
            "struct Group {{ offset: vec2<f32>, colour: vec4<f32>, }}; @group(1) @binding(0) var<uniform> selected: Group; @fragment fn fs_selected() -> @location(0) vec4<f32> {{ return vec4<f32>(({colour}).rgb, 1.0); }}"
        ))),
        entry_point: "fs_selected".into(),
        kind: StageKind::Fragment,
    };
    program
}

pub(super) fn group(id: u64, choice: u16, offset: f32, colour: [f32; 4]) -> InstanceGroup {
    let mut prefix = Vec::new();
    prefix.extend_from_slice(&offset.to_le_bytes());
    prefix.extend_from_slice(&0.0_f32.to_le_bytes());
    prefix.extend_from_slice(&[0; 8]);
    prefix.extend_from_slice(
        &colour
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    InstanceGroup {
        id,
        format: 0,
        choice,
        bounds: [
            glam::Vec3::new(offset - 0.2, -0.2, 0.0),
            glam::Vec3::new(offset + 0.2, 0.2, 0.0),
        ],
        count: 1,
        data: GroupData::Uniform {
            semantic: EngineSemantic::named(SEMANTIC),
            prefix: prefix.into(),
        },
        draw: GroupDraw {
            material: 1,
            mesh: 1,
            level: 0,
            indices: 0..6,
            winding: crate::object::Winding::Ordinary,
        },
    }
}

pub(super) fn registrations() -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(program(0));
    programs.register(program(1));
    programs
}

pub(super) fn renderer(context: &GpuContext, groups: Vec<InstanceGroup>) -> ShadowedScene {
    renderer_for_scene(
        context,
        &super::declared_casters::declared_scene_without_declared_placements(),
        groups,
    )
}

pub(super) fn renderer_for_scene(
    context: &GpuContext,
    scene: &RenderScene,
    groups: Vec<InstanceGroup>,
) -> ShadowedScene {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations())
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(Arc::new(Selected(
            Arc::new(Mutex::new(DeclaredFrame {
                groups,
                constants: Vec::new(),
            })),
        )))));
    renderer
}

pub(super) fn pixels(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    read_rgba8(context, &renderer.scene_mut().gbuffer_texture(0).unwrap())
}

#[test]
fn adjacent_uniform_groups_bind_different_blocks() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = renderer(
        &context,
        vec![
            group(201, 0, -0.45, [1.0, 0.0, 0.0, 1.0]),
            group(202, 0, 0.45, [0.0, 1.0, 0.0, 1.0]),
        ],
    );
    let image = pixels(&mut renderer, &context);
    let width = renderer.scene_mut().gbuffer_texture(0).unwrap().width() as usize;
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(i, p)| i % width < width / 2 && *p == RED)
    );
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(i, p)| i % width >= width / 2 && *p == GREEN)
    );
    assert_eq!(
        renderer.scene_mut().statistics().passes.gbuffer_groups,
        crate::draw::DrawCount {
            calls: 2,
            instances: 2
        }
    );
}

#[test]
fn adjacent_uniform_groups_with_different_choices_keep_both_colours() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = renderer(
        &context,
        vec![
            group(206, 0, -0.45, [1.0, 0.0, 0.0, 1.0]),
            group(207, 1, 0.45, [1.0, 0.0, 0.0, 1.0]),
        ],
    );
    let image = pixels(&mut renderer, &context);
    let width = renderer.scene_mut().gbuffer_texture(0).unwrap().width() as usize;
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(i, p)| i % width < width / 2 && *p == RED)
    );
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(i, p)| i % width >= width / 2 && *p == GREEN)
    );
}

#[test]
fn short_uniform_prefix_zero_fills_the_reflected_block_tail() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut short = group(203, 0, 0.0, [1.0, 1.0, 1.0, 1.0]);
    short.data = GroupData::Uniform {
        semantic: EngineSemantic::named(SEMANTIC),
        prefix: Arc::from([0_u8; 8]),
    };
    assert!(pixels(&mut renderer(&context, vec![short]), &context).contains(&[0, 0, 0, 255]));
}

/// The records program with a resident texture in set 1. Its colour is black without the texture.
pub(super) fn textured_records_program() -> crate::object::GameMaterialProgram {
    let semantic = EngineSemantic::named("test.records_texture");
    let mut imports = crate::object::GameMaterialImports::default();
    imports.insert(
        semantic.clone(),
        crate::object::GameImportSource::ResidentTexture(TextureHandle::from_raw(0)),
    );
    let mut program = super::groups::group_program().with_imports(1, imports);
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
            "@group(1) @binding(0) var held: texture_2d<f32>; @fragment fn fs_records(@location(0) colour: vec4<f32>) -> @location(0) vec4<f32> { return vec4<f32>(colour.rgb * step(0.5, textureLoad(held, vec2<i32>(0, 0), 0).r), 1.0); }",
        )),
        entry_point: "fs_records".into(),
        kind: StageKind::Fragment,
    };
    program
}

#[test]
fn uniform_group_followed_by_records_group_restores_the_records_binding() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(
        &context,
        &super::declared_casters::declared_scene_without_declared_placements(),
        settings(),
    )
    .unwrap();
    let mut programs = registrations();
    programs.register(textured_records_program().with_choice(2));
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    let records = [0.0_f32, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut record_group = group(204, 2, 0.0, [0.0, 0.0, 0.0, 1.0]);
    record_group.data = GroupData::Records(records.into());
    let source = Arc::new(Selected(Arc::new(Mutex::new(DeclaredFrame {
        groups: vec![group(203, 0, -0.45, [1.0, 0.0, 0.0, 1.0]), record_group],
        constants: Vec::new(),
    }))));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    let image = pixels(&mut renderer, &context);
    assert!(image.contains(&RED), "uniform group draws");
    assert!(
        image.contains(&GREEN),
        "records group draws from its own stream and its own set 1"
    );
}

#[test]
fn a_uniform_group_without_instances_takes_no_buffer_and_draws_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut empty = group(209, 0, -0.45, [0.0, 1.0, 0.0, 1.0]);
    empty.count = 0;
    let mut renderer = renderer(
        &context,
        vec![empty, group(210, 0, 0.45, [1.0, 0.0, 0.0, 1.0])],
    );
    let _ = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    let image = pixels(&mut renderer, &context);
    let draws = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    assert!(image.contains(&RED), "the group with an instance draws");
    assert!(!image.contains(&GREEN), "the empty group draws nothing");
    assert_eq!(draws, 1);
    let scene = renderer.scene_mut();
    assert_eq!(
        scene.statistics().passes.gbuffer_groups,
        crate::draw::DrawCount {
            calls: 1,
            instances: 1
        },
        "only the group with an instance is counted"
    );
    assert!(scene.declared_group_buffer_for_test(209).is_none());
    assert!(scene.declared_group_buffer_for_test(210).is_some());
}

/// The picture of one red group with `winding` under `cull`, and its declared draw count.
fn winding_pixels(
    winding: crate::object::Winding,
    cull: crate::object::GameCullMode,
    reverse: bool,
) -> (Vec<[u8; 4]>, usize) {
    let context = context();
    let mut programs = GameMaterialPrograms::default();
    let mut material = program(0).with_gbuffer_cull(cull);
    if reverse {
        material.stages.vertex.source = StageSource::Wgsl(Arc::from(
            "struct Group { offset: vec2<f32>, colour: vec4<f32>, }; @group(1) @binding(0) var<uniform> selected: Group; @vertex fn vs_selected(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(vec2<f32>(-position.x, position.y) + selected.offset, position.z, 1.0); }",
        ));
    }
    programs.register(material);
    let mut selected = group(221, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    selected.draw.winding = winding;
    let mut renderer = renderer(&context, vec![selected]);
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    let _ = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    let image = pixels(&mut renderer, &context);
    let draws = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    (image, draws)
}

#[test]
fn two_sided_uniform_group_draws_once_under_front_and_back_culling() {
    use crate::object::{GameCullMode, Winding};
    let _session = crate::test_support::SceneTestSession::acquire();
    for cull in [GameCullMode::Back, GameCullMode::Front] {
        for reverse in [false, true] {
            let (image, draws) = winding_pixels(Winding::TwoSided, cull, reverse);
            assert!(
                image.contains(&RED),
                "two-sided group draws with {cull:?}, reverse={reverse}"
            );
            assert_eq!(draws, 1, "one draw covers both faces with {cull:?}");
        }
    }
}

#[test]
fn a_uniform_group_with_one_face_is_culled_by_its_declared_winding() {
    use crate::object::{GameCullMode, Winding};
    let _session = crate::test_support::SceneTestSession::acquire();
    for (winding, cull, drawn) in [
        (Winding::Ordinary, GameCullMode::Back, true),
        (Winding::Mirrored, GameCullMode::Back, false),
        (Winding::Mirrored, GameCullMode::Front, true),
        (Winding::Ordinary, GameCullMode::Front, false),
    ] {
        let (image, _) = winding_pixels(winding, cull, false);
        assert_eq!(image.contains(&RED), drawn, "{winding:?} with {cull:?}");
    }
}
