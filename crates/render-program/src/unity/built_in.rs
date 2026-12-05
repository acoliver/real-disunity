//! Engine-authored programs for built-in shaders that have no player source.

use std::sync::Arc;

use worldrunner_unity_serialized::shader::{ParsedShader, Pass, StagePrograms, SubShader};
use worldrunner_unity_serialized::shader_parameters::{
    BufferMember, ConstantBuffer, DescriptorSlot, ResourceBinding, ResourceKind, VariantParameters,
};
use worldrunner_unity_serialized::shader_program::BindChannels;

use super::authored_state::{fixed, opaque_state};
use super::module::{StageKind, StageProgram};
use super::shader::{ProgramShader, ResolveError, Variant};

pub const SPRITES_DEFAULT: &str = "Sprites/Default";
pub const SPRITES_DEFAULT_QUEUE: i32 = 3000;

const SPRITE: &str = "
struct Material { tint: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>,
                   @location(2) color: vec4<f32>) -> Varying {
    // WGSL keeps clip Y as written; it does not apply the SPIR-V import flip.
    let clip = draw.view_projection * draw.object_to_world * vec4<f32>(position, 1.0);
    return Varying(clip, uv, color);
}
@fragment fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    return textureSample(image, image_sampler, in.uv) * in.color * material.tint;
}";

fn sprite_parameters() -> VariantParameters {
    let slot = |binding, stages| DescriptorSlot {
        set: 0,
        binding,
        stages,
    };
    let vertex = DescriptorSlot::VERTEX;
    let fragment = DescriptorSlot::FRAGMENT;
    let member = |name: &str, offset, rows| BufferMember {
        name: name.to_owned(),
        kind: 0,
        rows,
        columns: 4,
        is_matrix: rows == 4,
        array_size: 0,
        offset,
    };
    let buffer = |name: &str, size, members| ConstantBuffer {
        name: name.to_owned(),
        size,
        members,
        structs: Vec::new(),
    };
    let binding = |name: &str, slot, kind| ResourceBinding {
        name: name.to_owned(),
        slot,
        kind,
    };
    VariantParameters {
        constant_buffers: vec![
            buffer("Material", 16, vec![member("_Color", 0, 1)]),
            buffer(
                "Draw",
                128,
                vec![
                    member("unity_ObjectToWorld", 0, 4),
                    member("unity_MatrixVP", 64, 4),
                ],
            ),
        ],
        bindings: vec![
            binding("Material", slot(0, fragment), ResourceKind::ConstantBuffer),
            binding("Draw", slot(1, vertex), ResourceKind::ConstantBuffer),
            binding(
                "_MainTex",
                slot(2, fragment),
                ResourceKind::Texture {
                    sampler: Some(slot(3, fragment)),
                    dimension: 4,
                },
            ),
            binding("", slot(3, fragment), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

fn sprite_declaration() -> ParsedShader {
    let mut state = opaque_state();
    state.depth.write = fixed(0.0);
    state.depth.cull = fixed(0.0);
    let blend = &mut state.blend[0];
    blend.src = fixed(5.0); // SrcAlpha
    blend.dst = fixed(10.0); // OneMinusSrcAlpha
    blend.dst_alpha = blend.dst.clone();
    let pass = Pass {
        state,
        name_indices: Vec::new(),
        kind: 0,
        program_mask: 0b11,
        programs: StagePrograms::default(),
        has_instancing_variant: false,
        has_procedural_instancing_variant: false,
        use_name: String::new(),
        name: String::new(),
        texture_name: String::new(),
        tags: Vec::new(),
    };
    ParsedShader {
        properties: Vec::new(),
        sub_shaders: vec![SubShader {
            passes: vec![pass],
            tags: Vec::new(),
            lod: 0,
        }],
        keyword_names: Vec::new(),
        keyword_flags: Vec::new(),
        name: SPRITES_DEFAULT.to_owned(),
        custom_editor: String::new(),
        fallback: String::new(),
        dependencies: Vec::new(),
        pipeline_editors: Vec::new(),
        disable_no_sub_shaders_message: false,
    }
}

/// The standard unlit world sprite pass. It participates in the same lists as player shaders.
///
/// # Errors
/// Fails if the engine-authored WGSL cannot be prepared.
pub fn sprites_default() -> Result<ProgramShader, ResolveError> {
    let parameters = sprite_parameters();
    let source = Arc::from(SPRITE);
    let stage = |entry, kind| {
        let bindings = parameters
            .bindings
            .iter()
            .map(|binding| {
                let at = u32::from(binding.slot.binding);
                super::module::ResourceBinding {
                    set: 0,
                    unity_binding: at,
                    binding: at,
                    sampler_binding: None,
                }
            })
            .collect();
        StageProgram::from_wgsl(
            Arc::clone(&source),
            entry,
            kind,
            parameters.clone(),
            bindings,
        )
    };
    let variant = Variant {
        vertex: stage("vs_main", StageKind::Vertex)?,
        fragment: stage("fs_main", StageKind::Fragment)?,
        channels: BindChannels {
            channels: vec![[0, 0], [4, 1], [3, 2]],
            source_map: 0,
        },
        parameters,
    };
    Ok(ProgramShader::from_builtin(sprite_declaration(), variant))
}
