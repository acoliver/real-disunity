//! Tiny player-shaped shaders for tests: WGSL stand-ins with the records, parameters and vertex
//! input tables a Unity player stores for them, and the meshes they draw.

use super::{
    FRAGMENT, PassSpec, SyntheticShader, VERTEX, VariantSpec, binding, constant_buffer, fixed,
    matrix_member, shader, slot, vector_member,
};
use crate::unity::offscreen::frame::{ChannelFormat, Mesh, MeshChannel, MeshIndices, SubMesh};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};
use worldrunner_unity_serialized::shader_program::{
    ConstantBuffer as ProgramBuffer, ProgramParameters, ValueParam,
};

/// A vertex stage that places its position by the draw constants `_Place` (scale x, scale y,
/// offset x, offset y), and fragment stages that return the material's `_Tint`, or the tint with
/// blue raised by a quarter.
pub const TINT: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> { return material.tint; }
@fragment fn fs_bluer(in: VOut) -> @location(0) vec4<f32> {
    return material.tint + vec4<f32>(0.0, 0.0, 0.25, 0.0);
}";

/// A textured camera pass: the albedo texture sampled half a texture to the right of the
/// fragment, times the material's tint. `place.z` is the depth of the quad.
pub const ALBEDO: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var albedo: texture_2d<f32>;
@group(0) @binding(3) var albedo_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_shifted(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(albedo, albedo_sampler, in.uv + vec2<f32>(0.5, 0.0)) * material.tint;
}";

/// `TINT`'s vertex stage and a fragment stage with three colour outputs: the material's `_Tint`
/// at location 0, its red and green swapped at 1, and its red in the blue channel at 2. A red
/// tint gives red, green and blue.
pub const THREE_OUTPUTS: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
struct Outputs {
    @location(0) first: vec4<f32>,
    @location(1) second: vec4<f32>,
    @location(2) third: vec4<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> Outputs {
    var out: Outputs;
    out.first = material.tint;
    out.second = vec4<f32>(material.tint.g, material.tint.r, material.tint.b, material.tint.a);
    out.third = vec4<f32>(0.0, 0.0, material.tint.r, material.tint.a);
    return out;
}";

/// `TINT`'s vertex stage and a fragment stage that reads two textures, `_First` and `_Second`,
/// at the fragment's own texture coordinate and combines them: red of the first, green of both
/// added, blue of the second and the product of their alphas, all times the material's `_Tint`.
pub const COMBINE: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var first: texture_2d<f32>;
@group(0) @binding(3) var first_sampler: sampler;
@group(0) @binding(4) var second: texture_2d<f32>;
@group(0) @binding(5) var second_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let a = textureSample(first, first_sampler, in.uv);
    let b = textureSample(second, second_sampler, in.uv);
    return vec4<f32>(a.r, a.g + b.g, b.b, a.a * b.a) * material.tint;
}";

/// A camera pass that places its vertices by the draw's object-to-world and view-projection
/// matrices, and whose fragment stage reads three material vectors and a texture.
pub const MATRICES: &str = "
struct Material { tint: vec4<f32>, gain: vec4<f32>, bias: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var albedo: texture_2d<f32>;
@group(0) @binding(3) var albedo_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(albedo, albedo_sampler, in.uv) * material.tint * material.gain
        + material.bias;
}";

/// The constants of [`MATRICES`]: the material's `_Tint`, `_Gain` and `_Bias` in the fragment
/// stage, the draw's `_ObjectToWorld` and `_ViewProjection` in the vertex stage and an `_Albedo`
/// texture.
pub fn matrices_parameters() -> VariantParameters {
    let mut parameters = albedo_parameters();
    parameters.constant_buffers = vec![
        constant_buffer(
            "Material",
            48,
            vec![
                vector_member("_Tint", 0),
                vector_member("_Gain", 16),
                vector_member("_Bias", 32),
            ],
        ),
        constant_buffer(
            "Draw",
            128,
            vec![
                matrix_member("_ObjectToWorld", 0),
                matrix_member("_ViewProjection", 64),
            ],
        ),
    ];
    parameters
}

/// One pass tagged `Alpha` that draws with [`MATRICES`].
pub fn camera_matrices() -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(&[], MATRICES, "fs_main", matrices_parameters())],
        }],
    ))
}

/// A blit pass: the source texture times the tint, and a variant that shows the texel size.
pub const BLIT: &str = "
struct Material { tint: vec4<f32>, texel: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var main_tex: texture_2d<f32>;
@group(0) @binding(2) var main_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy, 0.0, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(main_tex, main_sampler, in.uv) * material.tint;
}
@fragment fn fs_texel(in: VOut) -> @location(0) vec4<f32> {
    // The texture and tint are read so that this pass binds what the others do; they add zero.
    let unused = textureSample(main_tex, main_sampler, in.uv) * material.tint * 0.0;
    return unused + vec4<f32>(
        f32(material.texel.z == 4.0),
        f32(material.texel.w == 2.0),
        f32(abs(material.texel.x - 0.25) < 0.000001),
        1.0,
    );
}
@fragment fn fs_inverted(in: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(main_tex, main_sampler, in.uv);
    let unused = material.tint * 0.0 + material.texel * 0.0;
    return unused + vec4<f32>(1.0 - texel.rgb, 1.0);
}";

/// A scene patch that reads element 2 of a texture array at its own texture coordinate.
pub const ARRAY_PATCH: &str = "
@group(0) @binding(0) var layers: texture_2d_array<f32>;
@group(0) @binding(1) var layers_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_layer(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(layers, layers_sampler, in.uv, 2);
}";

/// A blit pass that returns the texel of a cube texture in the direction of +Z, whatever the
/// source: the shape of a URP blit program, which reflects a cube slot beside the 2D one.
pub const CUBE_BLIT: &str = "
@group(0) @binding(0) var cube_tex: texture_cube<f32>;
@group(0) @binding(1) var cube_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy, 0.0, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_cube(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(cube_tex, cube_sampler, vec3<f32>(0.0, 0.0, 1.0));
}";

/// A blit pass that returns the texel of a 3D texture at its centre, whatever the source: the
/// shape of an Old World program that reflects a 3D noise texture beside its 2D source.
pub const VOLUME_BLIT: &str = "
@group(0) @binding(0) var volume_tex: texture_3d<f32>;
@group(0) @binding(1) var volume_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy, 0.0, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_volume(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(volume_tex, volume_sampler, vec3<f32>(0.5, 0.5, 0.5));
}";

/// A blit pass that reads the depth of its source through a comparison sampler, as a URP shadow
/// map read does: the result is 1 where `reference` is at most the stored depth and 0 elsewhere.
#[must_use]
pub fn shadow_blit_wgsl(reference: f32) -> String {
    format!(
        "
@group(0) @binding(0) var shadow_tex: texture_depth_2d;
@group(0) @binding(1) var shadow_compare: sampler_comparison;
struct VOut {{ @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {{
    var out: VOut;
    out.position = vec4<f32>(position.xy, 0.0, 1.0);
    out.uv = uv;
    return out;
}}
@fragment fn fs_shadow(in: VOut) -> @location(0) vec4<f32> {{
    let lit = textureSampleCompare(shadow_tex, shadow_compare, in.uv, {reference:?});
    return vec4<f32>(lit, lit, lit, 1.0);
}}"
    )
}

/// The depth texture of [`shadow_blit_wgsl`] under the property `name`, with its comparison
/// sampler.
pub fn shadow_blit_parameters(name: &str) -> VariantParameters {
    VariantParameters {
        constant_buffers: Vec::new(),
        bindings: vec![
            binding(
                name,
                slot(0, 0, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 1, FRAGMENT)),
                    dimension: 4,
                },
            ),
            binding("", slot(0, 1, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

/// Position (source channel 0) feeds input 0 and the first texture coordinate (source channel
/// 4) feeds input 1.
pub const POSITION_AND_UV: [[i8; 2]; 2] = [[0, 0], [4, 1]];
pub const POSITION: i8 = 0;
pub const UV: i8 = 4;

/// The same inputs as [`POSITION_AND_UV`], numbered as the Unity 6 player's tables number the
/// shader inputs of most variants: 13 more than the SPIR-V location.
pub const POSITION_AND_UV_FROM_13: [[i8; 2]; 2] = [[0, 13], [4, 14]];

/// The `_Tint` constants of the fragment stage at binding 0 and the `_Place` constants of the
/// vertex stage at binding 1.
pub fn tint_parameters() -> VariantParameters {
    VariantParameters {
        constant_buffers: vec![
            constant_buffer("Material", 16, vec![vector_member("_Tint", 0)]),
            constant_buffer("Draw", 16, vec![vector_member("_Place", 0)]),
        ],
        bindings: vec![
            binding(
                "Material",
                slot(0, 0, FRAGMENT),
                ResourceKind::ConstantBuffer,
            ),
            binding("Draw", slot(0, 1, VERTEX), ResourceKind::ConstantBuffer),
        ],
    }
}

/// `tint_parameters` and an albedo texture with its own sampler.
pub fn albedo_parameters() -> VariantParameters {
    let mut parameters = tint_parameters();
    parameters.bindings.push(binding(
        "_Albedo",
        slot(0, 2, FRAGMENT),
        ResourceKind::Texture {
            sampler: Some(slot(0, 3, FRAGMENT)),
            dimension: 4,
        },
    ));
    parameters.bindings.push(binding(
        "",
        slot(0, 3, FRAGMENT),
        ResourceKind::Sampler { state: 0 },
    ));
    parameters
}

/// `tint_parameters` and the two textures of [`COMBINE`], `_First` and `_Second`, each with its
/// own sampler.
pub fn combine_parameters() -> VariantParameters {
    let mut parameters = tint_parameters();
    for (name, texture, sampler) in [("_First", 2, 3), ("_Second", 4, 5)] {
        parameters.bindings.push(binding(
            name,
            slot(0, texture, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, sampler, FRAGMENT)),
                dimension: 4,
            },
        ));
        parameters.bindings.push(binding(
            "",
            slot(0, sampler, FRAGMENT),
            ResourceKind::Sampler { state: 0 },
        ));
    }
    parameters
}

/// The blit pass's constants and its source texture, which the blit binds under `main`.
pub fn blit_parameters(main: &str) -> VariantParameters {
    VariantParameters {
        constant_buffers: vec![constant_buffer(
            "Material",
            32,
            vec![
                vector_member("_Tint", 0),
                vector_member(&format!("{main}_TexelSize"), 16),
            ],
        )],
        bindings: vec![
            binding(
                "Material",
                slot(0, 0, FRAGMENT),
                ResourceKind::ConstantBuffer,
            ),
            binding(
                main,
                slot(0, 1, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 2, FRAGMENT)),
                    dimension: 4,
                },
            ),
            binding("", slot(0, 2, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

/// The patch's texture array, which a scene draw binds, with its sampler.
pub fn array_patch_parameters() -> VariantParameters {
    VariantParameters {
        constant_buffers: Vec::new(),
        bindings: vec![
            binding(
                "_Layers",
                slot(0, 0, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 1, FRAGMENT)),
                    dimension: 10,
                },
            ),
            binding("", slot(0, 1, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

/// The cube texture of [`CUBE_BLIT`] under the property `name`, with its sampler.
pub fn cube_blit_parameters(name: &str) -> VariantParameters {
    VariantParameters {
        constant_buffers: Vec::new(),
        bindings: vec![
            binding(
                name,
                slot(0, 0, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 1, FRAGMENT)),
                    dimension: 8,
                },
            ),
            binding("", slot(0, 1, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

/// The 3D texture of [`VOLUME_BLIT`] under the property `name`, with its sampler.
pub fn volume_blit_parameters(name: &str) -> VariantParameters {
    VariantParameters {
        constant_buffers: Vec::new(),
        bindings: vec![
            binding(
                name,
                slot(0, 0, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 1, FRAGMENT)),
                    dimension: 6,
                },
            ),
            binding("", slot(0, 1, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

pub fn variant(
    keywords: &[&'static str],
    wgsl: &str,
    fragment: &'static str,
    parameters: VariantParameters,
) -> VariantSpec {
    VariantSpec {
        keywords: keywords.to_vec(),
        wgsl: wgsl.to_owned(),
        entries: ["vs_main", fragment],
        parameters,
        fragment_spirv: None,
        channels: POSITION_AND_UV.to_vec(),
    }
}

pub fn tint_variant(keywords: &[&'static str], fragment: &'static str) -> VariantSpec {
    variant(keywords, TINT, fragment, tint_parameters())
}

/// Turns culling off in every pass, so the tests do not depend on a quad's winding.
pub fn no_cull(mut synthetic: SyntheticShader) -> SyntheticShader {
    for pass in &mut synthetic.shader.parsed.sub_shaders[0].passes {
        pass.state.depth.cull = fixed(0.0);
    }
    synthetic
}

/// Two passes tagged `LightMode` `Alpha` and `Beta`. Keywords `K_BLUER` and `K_OTHER` are the
/// shader's. `Alpha` has the variants `{}` and `{K_BLUER}` and `Beta` has `{K_OTHER}` and
/// `{K_BLUER, K_OTHER}`, so `Beta` has no variant for the empty set.
pub fn two_passes() -> SyntheticShader {
    shader(
        &["K_BLUER", "K_OTHER"],
        &[
            PassSpec {
                tags: vec![("LIGHTMODE", "Alpha")],
                variants: vec![
                    tint_variant(&[], "fs_main"),
                    tint_variant(&["K_BLUER"], "fs_bluer"),
                ],
            },
            PassSpec {
                tags: vec![("LIGHTMODE", "Beta")],
                variants: vec![
                    tint_variant(&["K_OTHER"], "fs_main"),
                    tint_variant(&["K_BLUER", "K_OTHER"], "fs_bluer"),
                ],
            },
        ],
    )
}

/// One pass tagged `Alpha` that tints, whose vertex input table is `channels`.
pub fn camera_pass_with_table(channels: &[[i8; 2]]) -> SyntheticShader {
    camera_pass_reading(TINT, channels)
}

/// One pass tagged `Alpha` of `wgsl`, which has the `TINT` entry points and constants and whose
/// vertex input table is `channels`.
pub fn camera_pass_reading(wgsl: &str, channels: &[[i8; 2]]) -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![VariantSpec {
                channels: channels.to_vec(),
                ..variant(&[], wgsl, "fs_main", tint_parameters())
            }],
        }],
    ))
}

/// One pass tagged `Alpha` of `wgsl` with the constants and textures of `parameters`.
fn camera_pass_reading_with(wgsl: &str, parameters: VariantParameters) -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(&[], wgsl, "fs_main", parameters)],
        }],
    ))
}

/// `TINT` with a third vertex input of type `ty` at location 2, which the fragment stage turns
/// into its result with `combine`, an expression over `material.tint` and `in.extra`. The input
/// is passed on flat, so a type of integers needs no interpolation.
#[must_use]
pub fn tint_with_extra_input(ty: &str, combine: &str) -> String {
    format!(
        "
struct Material {{ tint: vec4<f32> }}
struct Draw {{ place: vec4<f32> }}
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut {{
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) extra: {ty},
}}
@vertex fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) extra: {ty},
) -> VOut {{
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    out.extra = extra;
    return out;
}}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {{ return {combine}; }}"
    )
}

/// One pass tagged `Alpha` whose fragment stage writes the three colour outputs of
/// [`THREE_OUTPUTS`].
pub fn camera_pass_three_outputs() -> SyntheticShader {
    camera_pass_reading(THREE_OUTPUTS, &POSITION_AND_UV)
}

/// One pass tagged `Alpha` that combines the textures `_First` and `_Second` as [`COMBINE`] says.
pub fn camera_pass_combining() -> SyntheticShader {
    camera_pass_reading_with(COMBINE, combine_parameters())
}

/// One pass tagged `Alpha` that tints, as [`camera_passes`] does, whose variant lists the vertex
/// stage's `Draw` buffer with no members. The pass's name table and its vertex program's common
/// parameters give `_Place` in `Draw`, as the Unity 6 player stores a member that every variant of
/// a program shares.
pub fn camera_pass_with_common_place() -> SyntheticShader {
    let mut parameters = tint_parameters();
    parameters.constant_buffers[1].members.clear();
    let mut synthetic = no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(&[], TINT, "fs_main", parameters)],
        }],
    ));
    let pass = &mut synthetic.shader.parsed.sub_shaders[0].passes[0];
    pass.name_indices = vec![("Draw".to_owned(), 7), ("_Place".to_owned(), 9)];
    pass.programs.vertex.common_parameters = ProgramParameters {
        constant_buffers: vec![ProgramBuffer {
            name_index: 7,
            matrices: Vec::new(),
            vectors: vec![ValueParam {
                name_index: 9,
                index: 0,
                array_size: 0,
                kind: 0,
                dimension: 4,
            }],
            structs: Vec::new(),
            size: 16,
            partial: true,
        }],
        ..ProgramParameters::default()
    };
    synthetic
}

/// One pass tagged `Alpha` that tints, and one tagged `Gamma` that samples the albedo texture.
pub fn camera_passes() -> SyntheticShader {
    no_cull(shader(
        &[],
        &[
            PassSpec {
                tags: vec![("LIGHTMODE", "Alpha")],
                variants: vec![tint_variant(&[], "fs_main")],
            },
            PassSpec {
                tags: vec![("LIGHTMODE", "Gamma")],
                variants: vec![variant(&[], ALBEDO, "fs_shifted", albedo_parameters())],
            },
        ],
    ))
}

/// One pass that draws the array patch.
pub fn array_patch() -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(
                &[],
                ARRAY_PATCH,
                "fs_layer",
                array_patch_parameters(),
            )],
        }],
    ))
}

/// Blit passes: 0 multiplies the source by the tint, 1 shows the texel size, 2 inverts. The
/// source is the texture property `main`.
pub fn blit_passes(main: &str) -> SyntheticShader {
    no_cull(shader(
        &[],
        &["fs_main", "fs_texel", "fs_inverted"].map(|fragment| PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], BLIT, fragment, blit_parameters(main))],
        }),
    ))
}

/// One blit pass that reads the cube texture property `name` and returns what it holds.
pub fn cube_blit(name: &str) -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(
                &[],
                CUBE_BLIT,
                "fs_cube",
                cube_blit_parameters(name),
            )],
        }],
    ))
}

/// One blit pass that reads the 3D texture property `name` and returns what it holds.
pub fn volume_blit(name: &str) -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(
                &[],
                VOLUME_BLIT,
                "fs_volume",
                volume_blit_parameters(name),
            )],
        }],
    ))
}

/// One blit pass that compares `reference` with the depth of the texture property `name`.
pub fn shadow_blit(name: &str, reference: f32) -> SyntheticShader {
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(
                &[],
                &shadow_blit_wgsl(reference),
                "fs_shadow",
                shadow_blit_parameters(name),
            )],
        }],
    ))
}

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A quad over clip space with its texture coordinates, as two triangles of an indexed mesh at
/// depth `z`. Row 0 of the image is clip y of -1, so the texture coordinate is the image's own.
pub fn quad(z: f32) -> Mesh {
    let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
    let positions: Vec<f32> = corners.iter().flat_map(|&(x, y)| [x, y, z]).collect();
    let uvs: Vec<f32> = corners
        .iter()
        .flat_map(|&(x, y)| [f32::midpoint(x, 1.0), f32::midpoint(y, 1.0)])
        .collect();
    Mesh {
        vertex_count: 4,
        channels: vec![
            MeshChannel {
                source: POSITION,
                format: ChannelFormat::Float32x3,
                bytes: floats(&positions),
            },
            MeshChannel {
                source: UV,
                format: ChannelFormat::Float32x2,
                bytes: floats(&uvs),
            },
        ],
        indices: MeshIndices::U16(vec![0, 1, 2, 2, 1, 3]),
        sub_meshes: vec![SubMesh {
            first: 0,
            count: 6,
            base_vertex: 0,
        }],
    }
}

/// The same quad as six vertices with no indices, which is what a blit draws.
pub fn blit_quad() -> Mesh {
    let corners = [
        (-1.0, -1.0),
        (1.0, -1.0),
        (-1.0, 1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
        (1.0, 1.0),
    ];
    let positions: Vec<f32> = corners.iter().flat_map(|&(x, y)| [x, y, 0.0]).collect();
    let uvs: Vec<f32> = corners
        .iter()
        .flat_map(|&(x, y)| [f32::midpoint(x, 1.0), f32::midpoint(y, 1.0)])
        .collect();
    Mesh {
        vertex_count: 6,
        channels: vec![
            MeshChannel {
                source: POSITION,
                format: ChannelFormat::Float32x3,
                bytes: floats(&positions),
            },
            MeshChannel {
                source: UV,
                format: ChannelFormat::Float32x2,
                bytes: floats(&uvs),
            },
        ],
        indices: MeshIndices::None,
        sub_meshes: vec![SubMesh {
            first: 0,
            count: 6,
            base_vertex: 0,
        }],
    }
}
