// Fixed-function additive blending can overflow the scene's half-float attachment.
// Saturate positive overflow before filtering, metering or temporal arithmetic.
fn hdr_input(v: f32) -> f32 {
    let bits = bitcast<u32>(v);
    if bits > 0x7f800000u { return 0.0; }
    if bits == 0x7f800000u { return 65504.0; }
    return min(v, 65504.0);
}

fn hdr_input_rgb(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(hdr_input(v.r), hdr_input(v.g), hdr_input(v.b));
}
