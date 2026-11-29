//! The synthetic shaders of the UI texture coordinate test. Each reads the first texture
//! coordinate set as four floats and the second set as four floats, and writes three of the six
//! components that a canvas mesh carries beyond `u` and `v` as its red, green and blue.
//! `texcoords_first` writes the third and fourth components of the first set and the first
//! component of the second; `texcoords_second` writes the other three of the second set.

use worldrunner_render_program::unity::synthetic::shaders::{no_cull, variant};
use worldrunner_render_program::unity::synthetic::{PassSpec, SyntheticShader, shader};

use super::parameters;

/// The source channels of the position and of the two texture coordinate sets, and the inputs
/// they feed.
const CHANNELS: [[i8; 2]; 3] = [[0, 0], [4, 1], [5, 2]];

const WGSL: &str = "
struct Material { tint: vec4<f32>, over: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv0: vec4<f32>,
    @location(1) uv1: vec4<f32>,
}
@vertex fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv0: vec4<f32>,
    @location(2) uv1: vec4<f32>,
) -> VOut {
    var out: VOut;
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    out.position = clip;
    out.uv0 = uv0;
    out.uv1 = uv1;
    return out;
}
@fragment fn fs_first(in: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.uv0.z, in.uv0.w, in.uv1.x, material.tint.w);
}
@fragment fn fs_second(in: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.uv1.y, in.uv1.z, in.uv1.w, material.tint.w);
}";

/// The shader of the file `texcoords_first` or `texcoords_second`.
pub(super) fn passes(file: &str) -> SyntheticShader {
    let fragment = match file {
        "texcoords_first" => "fs_first",
        "texcoords_second" => "fs_second",
        other => panic!("no texture coordinate shader {other}"),
    };
    let mut spec = variant(&[], WGSL, fragment, parameters());
    spec.channels = CHANNELS.to_vec();
    no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        }],
    ))
}
