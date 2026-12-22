// Integer sprite stamping into a tightly packed buffer of 32-bit words.
// One invocation walks the sprite list in order, so the last sprite that
// writes a pixel wins and a skipped pixel keeps its previous contents.
// Each sprite record is 13 words: first, stride, width, height, origin
// (i32 bits), clip (i32 bits: left, top, right, bottom), mode, key and
// palette first. Modes are 0 opaque, 1 colour key and 2 palette; the key
// word of a palette sprite is 256 when there is no key index.
@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read_write> destination: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;

struct Params {
    extent: vec2<u32>,
    count: u32,
    _pad: u32,
    data: array<u32>,
}

fn field(base: u32, index: u32) -> u32 {
    return params.data[base + index];
}

@compute @workgroup_size(1)
fn main() {
    for (var sprite = 0u; sprite < params.count; sprite++) {
        let base = sprite * 13u;
        let first = field(base, 0u);
        let stride = field(base, 1u);
        let width = field(base, 2u);
        let height = field(base, 3u);
        let origin_x = bitcast<i32>(field(base, 4u));
        let origin_y = bitcast<i32>(field(base, 5u));
        let clip_left = bitcast<i32>(field(base, 6u));
        let clip_top = bitcast<i32>(field(base, 7u));
        let clip_right = bitcast<i32>(field(base, 8u));
        let clip_bottom = bitcast<i32>(field(base, 9u));
        let mode = field(base, 10u);
        let key = field(base, 11u);
        let palette_first = field(base, 12u);
        for (var row = 0u; row < height; row++) {
            let dy = origin_y + i32(row);
            if dy < clip_top || dy >= clip_bottom || dy < 0 || dy >= i32(params.extent.y) {
                continue;
            }
            for (var col = 0u; col < width; col++) {
                let dx = origin_x + i32(col);
                if dx < clip_left || dx >= clip_right || dx < 0 || dx >= i32(params.extent.x) {
                    continue;
                }
                let word = source[first + row * stride + col];
                var skip = false;
                var value = word;
                if mode == 1u {
                    if word == key {
                        skip = true;
                    } else {
                        value = word & 0xffffff00u;
                    }
                } else if mode == 2u {
                    let index = word & 0xffu;
                    if key != 256u && index == key {
                        skip = true;
                    } else {
                        value = source[palette_first + index] & 0xffffff00u;
                    }
                }
                if !skip {
                    destination[u32(dy) * params.extent.x + u32(dx)] = value;
                }
            }
        }
    }
}
