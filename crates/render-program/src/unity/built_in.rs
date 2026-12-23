//! Engine-authored programs for built-in shaders that have no player source.

use std::sync::Arc;

use worldrunner_unity_serialized::shader::{ParsedShader, Pass, StagePrograms, SubShader};
use worldrunner_unity_serialized::shader_parameters::{
    BufferMember, ConstantBuffer, DescriptorSlot, ResourceBinding, ResourceKind, VariantParameters,
};
use worldrunner_unity_serialized::shader_program::BindChannels;
use worldrunner_unity_serialized::shader_state::ShaderState;

use super::authored_state::{fixed, opaque_state};
use super::module::{StageKind, StageProgram};
use super::shader::{ProgramShader, ResolveError, Variant};

pub const SPRITES_DEFAULT: &str = "Sprites/Default";
pub const SPRITES_DEFAULT_QUEUE: i32 = 3000;
pub const UI_DEFAULT: &str = "UI/Default";
pub const UI_DEFAULT_QUEUE: i32 = 3000;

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

/// The native UI overlay's look: the texel times the vertex colour. `_ClipRect` is measured in
/// the space of the mesh, as `[xmin, ymin, xmax, ymax]`.
const UI: &str = "
struct Material { clip_rect: vec4<f32>, use_alpha_clip: f32 }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>,
                   @location(2) color: vec4<f32>) -> Varying {
    var clip = draw.view_projection * draw.object_to_world * vec4<f32>(position, 1.0);
    // Negate clip Y as an imported SPIR-V stage does, so UI draws of both kinds share rows.
    clip.y = -clip.y;
    return Varying(clip, uv, color, position.xy);
}
@fragment fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    let colour = textureSample(image, image_sampler, in.uv) * in.color;
    let clipped = any(in.local < material.clip_rect.xy) || any(in.local > material.clip_rect.zw);
    if clipped || (material.use_alpha_clip != 0.0 && colour.a < 0.001) {
        discard;
    }
    return colour;
}";

fn member(name: &str, offset: i32, rows: i32, columns: i32) -> BufferMember {
    BufferMember {
        name: name.to_owned(),
        kind: 0,
        rows,
        columns,
        is_matrix: rows == 4,
        array_size: 0,
        offset,
    }
}

/// A `Material` buffer for the fragment stage, the object and view matrices for the vertex stage
/// and `_MainTex`.
fn textured_parameters(material_size: i32, material: Vec<BufferMember>) -> VariantParameters {
    let slot = |binding, stages| DescriptorSlot {
        set: 0,
        binding,
        stages,
    };
    let vertex = DescriptorSlot::VERTEX;
    let fragment = DescriptorSlot::FRAGMENT;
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
            buffer("Material", material_size, material),
            buffer(
                "Draw",
                128,
                vec![
                    member("unity_ObjectToWorld", 0, 4, 4),
                    member("unity_MatrixVP", 64, 4, 4),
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

/// One pass that blends by source alpha over its target, without depth writes or culling.
fn blended_declaration(name: &str, mut state: ShaderState) -> ParsedShader {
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
        name: name.to_owned(),
        custom_editor: String::new(),
        fallback: String::new(),
        dependencies: Vec::new(),
        pipeline_editors: Vec::new(),
        disable_no_sub_shaders_message: false,
    }
}

/// The state of `UI/Default`: the material sets the stencil and the colour mask, and a material
/// that sets none keeps the stencil and writes every channel.
fn ui_state() -> ShaderState {
    let mut state = opaque_state();
    state.blend[0].color_mask.property = Some("_ColorMask".into());
    let stencil = &mut state.stencil;
    stencil.reference.property = Some("_Stencil".into());
    stencil.both.pass.property = Some("_StencilOp".into());
    stencil.both.compare.property = Some("_StencilComp".into());
    stencil.read_mask.property = Some("_StencilReadMask".into());
    stencil.write_mask.property = Some("_StencilWriteMask".into());
    state
}

/// The standard unlit world sprite pass. It participates in the same lists as player shaders.
///
/// # Errors
/// Fails if the engine-authored WGSL cannot be prepared.
pub fn sprites_default() -> Result<ProgramShader, ResolveError> {
    program(
        SPRITE,
        blended_declaration(SPRITES_DEFAULT, opaque_state()),
        textured_parameters(16, vec![member("_Color", 0, 1, 4)]),
    )
}

/// The engine's `UI/Default`, for a player whose data holds no program for it.
///
/// # Errors
/// Fails if the engine-authored WGSL cannot be prepared.
pub fn ui_default() -> Result<ProgramShader, ResolveError> {
    let members = vec![
        member("_ClipRect", 0, 1, 4),
        member("_UseUIAlphaClip", 16, 1, 1),
    ];
    program(
        UI,
        blended_declaration(UI_DEFAULT, ui_state()),
        textured_parameters(32, members),
    )
}

/// A program of one variant that reads position, the first texture coordinates and colour.
fn program(
    wgsl: &str,
    declaration: ParsedShader,
    parameters: VariantParameters,
) -> Result<ProgramShader, ResolveError> {
    let source = Arc::from(wgsl);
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
    Ok(ProgramShader::from_builtin(declaration, variant))
}
