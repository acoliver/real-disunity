@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<storage, read> params: array<u32>;

// Header: width, height, layer count, flip. Eleven words per layer.
fn field(layer: u32, index: u32) -> u32 {
    return params[4u + layer * 11u + index];
}
fn mix_channel(source: u32, current: u32, weight: u32, divisor: u32) -> u32 {
    return (source * weight + current * (divisor - weight)) / divisor;
}
@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params[0];
    let height = params[1];
    if id.x >= width || id.y >= height { return; }
    let logical_y = select(height - 1u - id.y, id.y, params[3] == 0u);
    let x = i32(id.x);
    let y = i32(logical_y);
    var r = 0u;
    var g = 0u;
    var b = 0u;
    var a = 255u;
    for (var layer = 0u; layer < params[2]; layer++) {
        let kind = field(layer, 0u);
        let opacity = field(layer, 9u);
        var sr = 0u;
        var sg = 0u;
        var sb = 0u;
        var sa = 255u;
        var covered = true;
        if kind == 1u {
            let packed = field(layer, 1u);
            sr = (packed >> 16u) & 255u;
            sg = (packed >> 8u) & 255u;
            sb = packed & 255u;
        } else {
            let w = field(layer, 2u);
            let h = field(layer, 3u);
            let left = bitcast<i32>(field(layer, 4u));
            let top = bitcast<i32>(field(layer, 5u));
            let right = bitcast<i32>(field(layer, 6u));
            let bottom = bitcast<i32>(field(layer, 7u));
            covered = id.x < w && logical_y < h && x >= left && y >= top && x < right && y < bottom;
            if covered {
                let word = pixels[field(layer, 1u) + logical_y * w + id.x];
                sr = word >> 24u;
                sg = (word >> 16u) & 255u;
                sb = (word >> 8u) & 255u;
                sa = select(255u, word & 255u, field(layer, 8u) != 0u);
            }
        }
        if covered && opacity != 0u {
            let weight = sa * opacity / 255u;
            // Full weight copies the source whichever divisor the layer uses.
            let divisor = select(field(layer, 10u), 255u, weight == 255u);
            r = mix_channel(sr, r, weight, divisor);
            g = mix_channel(sg, g, weight, divisor);
            b = mix_channel(sb, b, weight, divisor);
            a = mix_channel(sa, a, weight, divisor);
        }
    }
    textureStore(out, vec2<i32>(x, i32(id.y)), vec4<f32>(f32(r), f32(g), f32(b), f32(a)) / 255.0);
}
