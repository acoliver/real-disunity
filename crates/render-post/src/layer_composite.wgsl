// Integer layer composition into an rgba8unorm storage texture, starting
// from opaque black. Each invocation composites every layer, in order, for
// one destination pixel and writes it once. Each layer record is 10 words:
// kind (0 image, 1 colour), first or packed rgb, width, height, clip
// (i32 bits: left, top, right, bottom), flags (bit 0: low byte is alpha),
// opacity. Colour layers ignore every field but kind, packed rgb and
// opacity. Both divisions truncate; the weight uses the source alpha.
@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<uniform> params: Params;

struct Params {
    extent: vec2<u32>,
    count: u32,
    flip: u32,
    _pad: u32,
    data: array<u32>,
}

fn field(base: u32, index: u32) -> u32 {
    return params.data[base + index];
}

fn mix_channel(source: u32, current: u32, weight: u32) -> u32 {
    return (source * weight + current * (255u - weight)) / 255u;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.extent.x || id.y >= params.extent.y {
        return;
    }
    let x = i32(id.x);
    let logical_y = select(
        i32(params.extent.y) - 1 - i32(id.y),
        i32(id.y),
        params.flip == 0u,
    );
    var red = 0u;
    var green = 0u;
    var blue = 0u;
    var alpha = 255u;
    for (var layer = 0u; layer < params.count; layer++) {
        let base = layer * 10u;
        let kind = field(base, 0u);
        let opacity = field(base, 9u);
        if kind == 1u {
            let packed = field(base, 1u);
            let weight = opacity;
            red = mix_channel((packed >> 16u) & 0xffu, red, weight);
            green = mix_channel((packed >> 8u) & 0xffu, green, weight);
            blue = mix_channel(packed & 0xffu, blue, weight);
            alpha = mix_channel(255u, alpha, weight);
        } else {
            let width = field(base, 2u);
            let height = field(base, 3u);
            let clip_left = bitcast<i32>(field(base, 4u));
            let clip_top = bitcast<i32>(field(base, 5u));
            let clip_right = bitcast<i32>(field(base, 6u));
            let clip_bottom = bitcast<i32>(field(base, 7u));
            if u32(x) < width && u32(logical_y) < height
                && x >= clip_left && logical_y >= clip_top
                && x < clip_right && logical_y < clip_bottom
            {
                let word = pixels[field(base, 1u) + u32(logical_y) * width + u32(x)];
                let source_alpha = select(255u, word & 0xffu, field(base, 8u) != 0u);
                let weight = source_alpha * opacity / 255u;
                red = mix_channel(word >> 24u, red, weight);
                green = mix_channel((word >> 16u) & 0xffu, green, weight);
                blue = mix_channel((word >> 8u) & 0xffu, blue, weight);
                alpha = mix_channel(source_alpha, alpha, weight);
            }
        }
    }
    textureStore(
        out,
        vec2<i32>(i32(id.x), i32(id.y)),
        vec4<u8>(u8(red), u8(green), u8(blue), u8(alpha)),
    );
}
