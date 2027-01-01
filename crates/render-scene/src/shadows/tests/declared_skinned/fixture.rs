use super::super::fixture::effects;
use super::super::*;
use crate::object::{
    GameImportSource, GameMaterialImports, GameMaterialProgram, GameMaterialPrograms,
    GameStageSources,
};
use std::sync::Arc;
use worldrunner_render_plan::{
    AttributeFormat, DeclaredAttribute, DeclaredFormatId, DeclaredVertexFormat, DeclaredVertices,
    MeshHandle, RenderScene, SceneAffineMatrix, SceneGeometry, SceneMesh, SceneMeshLod,
    SceneObject, SceneParts, SceneSkeleton, SceneSkinInfluence, SceneSkinPose, SceneTransform,
    SkeletonHandle, SkinPoseHandle,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

pub(super) const WGSL: &str = "
struct Frame { view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<storage, read> skin_palette: array<vec4<f32>>;
@group(3) @binding(0) var<uniform> declared_unpack: vec4<f32>;
struct Out { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> }
fn joint_position(p: vec3<f32>, pose: u32, joint: u32) -> vec3<f32> {
 let base = (pose + joint) * 3u; let point = vec4<f32>(p, 1.0);
 return vec3<f32>(dot(skin_palette[base], point), dot(skin_palette[base + 1u], point), dot(skin_palette[base + 2u], point));
}
@vertex fn vs_game(@location(0) position: vec3<f32>, @location(12) skin: vec2<u32>, @location(15) skin_desc: vec4<u32>, @location(3) c0: vec4<f32>, @location(4) c1: vec4<f32>, @location(5) c2: vec4<f32>, @location(6) c3: vec4<f32>) -> Out {
 let p = position * declared_unpack.xyz; if (skin.y == 0u) { var out: Out; let world = c0.xyz * p.x + c1.xyz * p.y + c2.xyz * p.z + c3.xyz; out.position = frame.view_projection * vec4<f32>(world, 1.0); out.colour = vec4<f32>(0.8, 0.2, 0.2, 1.0); return out; } var skinned = vec3<f32>(0.0);
 for (var lane = 0u; lane < 4u; lane++) { let joint = (skin.x >> (lane * 8u)) & 255u; let weight = (skin.y >> (lane * 8u)) & 255u; skinned += joint_position(p, skin_desc.x, joint) * (f32(weight) / 255.0); }
 let world = c0.xyz * skinned.x + c1.xyz * skinned.y + c2.xyz * skinned.z + c3.xyz;
 var out: Out; out.position = frame.view_projection * vec4<f32>(world, 1.0); out.colour = vec4<f32>(0.8, 0.2, 0.2, 1.0); return out;
}
@fragment fn fs_game(input: Out) -> @location(0) vec4<f32> { return input.colour; }
@fragment fn fs_mask(input: Out) { if (input.colour.a < 0.5) { discard; } }
";

pub(super) fn format(skinned: bool) -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: if skinned {
            "packed-skinned"
        } else {
            "packed-rigid"
        }
        .into(),
        skinned,
        stride: 20,
        attributes: vec![
            DeclaredAttribute {
                location: 0,
                offset: 0,
                format: AttributeFormat::Float32x3,
            },
            DeclaredAttribute {
                location: 12,
                offset: 12,
                format: AttributeFormat::Uint32x2,
            },
        ],
    }
}

fn packed_vertex(x: f32, y: f32, skin: [u32; 2]) -> Vec<u8> {
    [
        x.to_le_bytes(),
        y.to_le_bytes(),
        0.0_f32.to_le_bytes(),
        skin[0].to_le_bytes(),
        skin[1].to_le_bytes(),
    ]
    .concat()
}

fn millimeters(value: f64) -> i64 {
    value
        .round()
        .to_string()
        .parse()
        .expect("fixture vertex millimeters are integral")
}

pub(super) fn mesh(format_id: u16, offset: f32, skinned: bool) -> SceneMesh {
    let mut bytes = Vec::new();
    let influence = |joint, weight| SceneSkinInfluence {
        joints: [joint, 0, 0, 0],
        weights: [weight, 0, 0, 0],
    };
    for (index, [x, y]) in [
        [-1.0, -0.5],
        [-0.5, -0.5],
        [-0.5, 0.5],
        [-1.0, 0.5],
        [-0.4, -0.5],
        [0.0, -0.5],
        [0.0, 0.5],
        [-0.4, 0.5],
        [0.1, -0.5],
        [0.6, -0.5],
        [0.6, 0.5],
        [0.1, 0.5],
    ]
    .into_iter()
    .enumerate()
    {
        let skin = if skinned {
            crate::skinning::skin_word(influence(
                u8::from(index >= 4),
                if (4..8).contains(&index) { 0 } else { 255 },
            ))
        } else {
            [0, 0]
        };
        bytes.extend(packed_vertex(x + offset, y, skin));
    }
    let indices = (0..3_u32)
        .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|index| quad * 4 + index))
        .collect::<Vec<_>>();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(format_id),
            bytes: bytes.into(),
            unpack: Some([1.0; 4]),
        },
        indices.into(),
        (
            [-1_000 + millimeters(f64::from(offset) * 1_000.0), -500, 0],
            [millimeters((f64::from(offset) + 0.6) * 1_000.0), 500, 0],
        ),
    );
    let lod = if skinned {
        lod.with_skin_declaration(SkeletonHandle::from_raw(0), 2)
            .expect("packed skin declaration validates")
    } else {
        lod
    };
    SceneMesh::new(vec![lod]).expect("packed mesh validates")
}

pub(super) fn posed_rigid_scene(shift_mm: i64) -> RenderScene {
    let mut bytes = Vec::new();
    for (index, [x, y]) in [
        [-1.0, -0.5],
        [-0.5, -0.5],
        [-0.5, 0.5],
        [-1.0, 0.5],
        [-0.4, -0.5],
        [0.0, -0.5],
        [0.0, 0.5],
        [-0.4, 0.5],
        [0.1, -0.5],
        [0.6, -0.5],
        [0.6, 0.5],
        [0.1, 0.5],
    ]
    .into_iter()
    .enumerate()
    {
        let moved_x = if index >= 8 {
            x + crate::geometry::millimeter_to_meter(shift_mm)
        } else {
            x
        };
        bytes.extend(packed_vertex(moved_x, y, [0, 0]));
    }
    let indices = (0..3_u32)
        .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|index| quad * 4 + index))
        .collect::<Vec<_>>();
    let rigid = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: Some([1.0; 4]),
        },
        indices.into(),
        ([-1_000, -500, 0], [(shift_mm + 600).max(1_000), 500, 0]),
    );
    let template = super::super::fixture::scene(&[], 600_000, None);
    let rigid_object = SceneObject::new(
        SceneTransform::from_uniform_scale([0, 0, 1_000], 1_000_000),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(1),
    );
    let geometry = SceneGeometry::new(
        vec![SceneMesh::new(vec![rigid]).expect("posed rigid mesh validates")],
        vec![rigid_object],
    )
    .expect("posed rigid geometry validates")
    .with_declared_formats(vec![format(false)])
    .expect("rigid declared format validates");
    RenderScene::new(SceneParts {
        resources: template.resources().clone(),
        geometry,
        terrain: None,
        effects: Some(effects(600_000)),
    })
    .expect("posed rigid reference scene validates")
}

pub(super) fn pose(shift_mm: i64) -> SceneSkinPose {
    let matrices = vec![
        SceneAffineMatrix::IDENTITY,
        SceneAffineMatrix {
            translation_millimeters: [shift_mm, 0, 0],
            ..SceneAffineMatrix::IDENTITY
        },
    ];
    SceneSkinPose::new(matrices.clone(), matrices).expect("two-joint pose validates")
}

pub(super) fn scene(poses: Vec<SceneSkinPose>, objects: Vec<SceneObject>) -> RenderScene {
    let source = super::super::fixture::scene(&[], 600_000, None);
    let skeleton = SceneSkeleton::new(vec![None, Some(0)], vec![SceneAffineMatrix::IDENTITY; 2])
        .expect("two-joint skeleton validates");
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![mesh(0, 0.0, true)],
        objects,
        vec![skeleton],
        poses,
    )
    .expect("packed skinned geometry validates")
    .with_declared_formats(vec![format(true)])
    .expect("declared format validates");
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: Some(effects(600_000)),
    })
    .expect("packed skinned scene validates")
}

pub(super) fn object(position: [i64; 3], pose: u32) -> SceneObject {
    SceneObject::new(
        SceneTransform::from_uniform_scale(position, 1_000_000),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(1),
    )
    .with_skin_pose(SkinPoseHandle::from_raw(pose))
}

pub(super) fn programs() -> GameMaterialPrograms {
    let semantic = EngineSemantic::named("game.skin_palette");
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::ResidentSkinPalette);
    let stage = |entry: &str, kind| StageModule {
        source: StageSource::Wgsl(Arc::from(WGSL)),
        entry_point: entry.into(),
        kind,
    };
    let stages = GameStageSources::new(
        stage("vs_game", StageKind::Vertex),
        stage("fs_game", StageKind::Fragment),
        Some(stage("fs_mask", StageKind::Fragment)),
    );
    let mut program = GameMaterialProgram::new(0, stages).with_imports(1, imports);
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic),
        visibility: wgpu::ShaderStages::VERTEX,
        kind: ResourceKind::Storage {
            access: StorageAccess::ReadOnly,
            min_size: 0,
        },
    }]);
    program.skinned = true;
    let mut result = GameMaterialPrograms::default();
    result.register(program);
    result
}

fn rigid_program(format_id: u16) -> GameMaterialProgram {
    let source = "struct Frame { view_projection: mat4x4<f32> }\n@group(0) @binding(0) var<uniform> frame: Frame;\n@group(3) @binding(0) var<uniform> declared_unpack: vec4<f32>;\nstruct Out { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> }\n@vertex fn vs_rigid(@location(0) position: vec3<f32>, @location(3) c0: vec4<f32>, @location(4) c1: vec4<f32>, @location(5) c2: vec4<f32>, @location(6) c3: vec4<f32>) -> Out { let p = position * declared_unpack.xyz; let world = c0.xyz * p.x + c1.xyz * p.y + c2.xyz * p.z + c3.xyz; var out: Out; out.position = frame.view_projection * vec4<f32>(world, 1.0); out.colour = vec4<f32>(0.2, 0.8, 0.2, 1.0); return out; }\n@fragment fn fs_rigid(input: Out) -> @location(0) vec4<f32> { return input.colour; }\n@fragment fn fs_rigid_mask(input: Out) { if (input.colour.a < 0.5) { discard; } }";
    let stage = |entry: &str, kind| StageModule {
        source: StageSource::Wgsl(Arc::from(source)),
        entry_point: entry.into(),
        kind,
    };
    let mut rigid = GameMaterialProgram::new(
        format_id,
        GameStageSources::new(
            stage("vs_rigid", StageKind::Vertex),
            stage("fs_rigid", StageKind::Fragment),
            Some(stage("fs_rigid_mask", StageKind::Fragment)),
        ),
    );
    rigid.materials.insert(
        1,
        worldrunner_render_program::runtime::ImportTable::default(),
    );
    rigid
}

pub(super) fn rigid_only_programs() -> GameMaterialPrograms {
    let mut result = GameMaterialPrograms::default();
    result.register(rigid_program(0));
    result
}

pub(super) fn programs_with_rigid() -> GameMaterialPrograms {
    let mut result = programs();
    result.register(rigid_program(1));
    result
}
