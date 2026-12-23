// Fixed-function additive blending can overflow the scene's half-float attachment.
const HDR_INPUT_MAX: f32 = 65504.0;

fn hdr_overflow(v: f32) -> bool {
    let bits = bitcast<u32>(v);
    return bits > bitcast<u32>(HDR_INPUT_MAX) && bits <= 0x7f800000u;
}

// Leave all other values to the reader's own signed and nonfinite input policy.
fn hdr_input(v: f32) -> f32 {
    return select(v, HDR_INPUT_MAX, hdr_overflow(v));
}

fn hdr_input_rgb(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(hdr_input(v.r), hdr_input(v.g), hdr_input(v.b));
}
