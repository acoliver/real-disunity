@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read_write> destination: array<u32>;
@group(0) @binding(2) var<storage, read> params: array<u32>;

// Header: width, height, sprite count, record words. Each record is
// first, stride, kind, key, palette, x0, y0, x1, y1, source_x, source_y.
fn field(sprite: u32, index: u32) -> u32 {
    return params[4u + sprite * 11u + index];
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params[0];
    let height = params[1];
    if id.x >= width || id.y >= height { return; }
    var result = destination[id.y * width + id.x];
    for (var sprite = 0u; sprite < params[2]; sprite++) {
        let x0 = field(sprite, 5u);
        let y0 = field(sprite, 6u);
        let x1 = field(sprite, 7u);
        let y1 = field(sprite, 8u);
        if id.x < x0 || id.x >= x1 || id.y < y0 || id.y >= y1 { continue; }
        let sx = field(sprite, 9u) + id.x - x0;
        let sy = field(sprite, 10u) + id.y - y0;
        let word = source[field(sprite, 0u) + sy * field(sprite, 1u) + sx];
        let kind = field(sprite, 2u);
        let key = field(sprite, 3u);
        if kind == 1u {
            if word != key { result = word & 0xffffff00u; }
        } else if kind == 2u {
            let index = word & 255u;
            if key == 256u || index != key {
                result = source[field(sprite, 4u) + index] & 0xffffff00u;
            }
        } else {
            result = word;
        }
    }
    destination[id.y * width + id.x] = result;
}
