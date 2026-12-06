//! A batch shader with two independent keyword axes for variant selection tests.

use super::{Fragment, KEYWORD, PLAIN, dots_parameters, dots_wgsl, spec};
use super::{PassSpec, SyntheticShader, no_cull, shader};
use worldrunner_unity_serialized::shader_parameters::VariantParameters;

pub const COLOUR: &str = "USE_VERTEX_COLOUR";
pub const QUALITY: &str = "QUALITY_LOW";

/// A DOTS variant that reads vertex colour when requested and otherwise writes white.
/// The quality axis marks the selected variant by writing blue when colour is off.
fn batch_variant(colour: bool, quality: bool, entries: usize) -> super::VariantSpec {
    let mut wgsl = dots_wgsl(entries, false, Fragment::Colour);
    let mut keywords = vec![KEYWORD];
    if colour {
        keywords.push(COLOUR);
        wgsl = wgsl.replace(
            "@builtin(instance_index)",
            "@location(1) colour: vec4<f32>,\n    @builtin(instance_index)",
        );
    }
    let value = match (colour, quality) {
        (true, _) => "colour",
        (false, true) => "vec4<f32>(0.0, 0.0, 1.0, 1.0)",
        (false, false) => "vec4<f32>(1.0)",
    };
    if quality {
        keywords.push(QUALITY);
    }
    wgsl = wgsl.replace("vec4<f32>(f32(element) / 8.0, 0.4, 0.6, 1.0 + 0.0)", value);
    let parameters = dots_parameters(i32::try_from(entries).unwrap(), false, Fragment::Colour);
    let mut variant = spec(&keywords, &wgsl, parameters);
    // A serialized table can retain an input the variant compiled out.
    variant.channels.push([3, 1]);
    variant
}

pub fn passes(entries: usize) -> SyntheticShader {
    let mut variants = vec![spec(
        &[],
        PLAIN,
        VariantParameters {
            constant_buffers: Vec::new(),
            bindings: Vec::new(),
        },
    )];
    for (colour, quality) in [(false, false), (true, false), (false, true), (true, true)] {
        variants.push(batch_variant(colour, quality, entries));
    }
    no_cull(shader(
        &[KEYWORD, COLOUR, QUALITY],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants,
        }],
    ))
}
