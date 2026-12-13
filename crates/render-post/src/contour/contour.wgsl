struct Style {
    outer: vec4<f32>,
    filler: vec4<f32>,
    edge: vec4<f32>,
    widths: vec4<f32>, // outer, inner, aberration shift, effect strength
    strengths: vec4<f32>, // grain, aberration, interlacing, fill present
    pulse: vec4<u32>, // period ms, exponent micro, blend, defined
}
struct Frame { jitter: vec4<f32>, clock: vec4<u32> }
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var ids: texture_2d<u32>;
@group(0) @binding(2) var<storage, read> styles: array<Style, 256>;
@group(0) @binding(3) var<uniform> frame: Frame;
override WORK_WIDTH: f32 = 1.0;
override WORK_HEIGHT: f32 = 1.0;
override REFERENCE_HEIGHT: f32 = 1080.0;
override MAX_RADIUS: i32 = 32;
override SAMPLES: i32 = 1;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
fn id_at(q: vec2<i32>) -> u32 {
    let size = vec2<i32>(textureDimensions(ids));
    let scale = vec2<f32>(size) / vec2<f32>(WORK_WIDTH, WORK_HEIGHT);
    let p = vec2<i32>(floor((vec2<f32>(q) + 0.5) * scale + frame.jitter.xy));
    if any(p < vec2<i32>(0)) || any(p >= size) { return 0u; }
    var best = 0u;
    var count = 0;
    for (var s = 0; s < SAMPLES; s++) {
        let candidate = textureLoad(ids, p, s).r;
        var votes = 0;
        for (var lane = 0; lane < SAMPLES; lane++) {
            votes += select(0, 1, textureLoad(ids, p, lane).r == candidate);
        }
        if votes > count || (votes == count && candidate < best) {
            best = candidate;
            count = votes;
        }
    }
    return best;
}
fn pulse(style: Style) -> f32 {
    if style.pulse.x == 0u { return 1.0; }
    let phase = f32(frame.clock.x % style.pulse.x) / f32(style.pulse.x);
    return pow((1.0 - cos(6.283185307179586 * phase)) * 0.5, f32(style.pulse.y) / 1000000.0);
}
fn coverage(distance: f32, radius: f32) -> f32 {
    return smoothstep(-0.5, 0.5, radius - distance);
}
fn display(v: f32) -> f32 {
    if v <= 0.0031308 { return 12.92 * v; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}
fn linear(v: f32) -> f32 {
    if v <= 0.04045 { return v / 12.92; }
    return pow((v + 0.055) / 1.055, 2.4);
}
fn encoded(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(display(rgb.r), display(rgb.g), display(rgb.b));
}
fn decoded(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(linear(rgb.r), linear(rgb.g), linear(rgb.b));
}
fn overlay(scene: vec3<f32>, color: vec4<f32>, strength: f32, additive: bool) -> vec3<f32> {
    let a = clamp(color.a * strength, 0.0, 1.0);
    if additive { return scene + color.rgb * a; }
    return mix(scene, color.rgb, a);
}
struct Winner { id: u32, distance: f32, pixel: vec2<i32> }
fn outline(q: vec2<i32>) -> Winner {
    var best = Winner(0u, 3.4e38, vec2<i32>(0));
    let scale = WORK_HEIGHT / REFERENCE_HEIGHT;
    for (var y = -MAX_RADIUS; y <= MAX_RADIUS; y++) {
        for (var x = -MAX_RADIUS; x <= MAX_RADIUS; x++) {
            let p = q + vec2<i32>(x, y);
            let id = id_at(p);
            if id == 0u { continue; }
            let distance = length(vec2<f32>(f32(x), f32(y)));
            if distance > styles[id].widths.x * scale { continue; }
            let coordinate_first = p.x < best.pixel.x || (p.x == best.pixel.x && p.y < best.pixel.y);
            if distance < best.distance || (distance == best.distance && (id < best.id || (id == best.id && coordinate_first))) {
                best = Winner(id, distance, p);
            }
        }
    }
    return best;
}
fn inner_band(q: vec2<i32>, id: u32, width: f32) -> f32 {
    if width == 0.0 { return 0.0; }
    let bound = i32(ceil(width));
    var nearest = width + 1.0;
    for (var y = -bound; y <= bound; y++) {
        for (var x = -bound; x <= bound; x++) {
            let d = length(vec2<f32>(f32(x), f32(y)));
            if d <= width && id_at(q + vec2<i32>(x, y)) != id { nearest = min(nearest, d); }
        }
    }
    return coverage(nearest, width);
}
fn noise(q: vec2<i32>) -> f32 {
    var h = u32(q.x) * 1664525u ^ u32(q.y) * 1013904223u ^ frame.clock.x * 747796405u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    return f32(h & 65535u) * (2.0 / 65535.0) - 1.0;
}
fn same_id_color(q: vec2<i32>, id: u32, center: vec3<f32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(source));
    if any(q < vec2<i32>(0)) || any(q >= size) || id_at(q) != id { return center; }
    return encoded(textureLoad(source, q, 0).rgb);
}
fn fill(q: vec2<i32>, id: u32, center: vec3<f32>, style: Style) -> vec3<f32> {
    let scale = WORK_HEIGHT / REFERENCE_HEIGHT;
    let shift = i32(round(style.widths.z * scale));
    let left = same_id_color(q - vec2<i32>(shift, 0), id, center);
    let right = same_id_color(q + vec2<i32>(shift, 0), id, center);
    let aberrated = vec3<f32>(left.r, center.g, right.b);
    let reference_row = i32(floor((f32(q.y) + 0.5) / scale));
    let rows = select(1.0, 1.0 - style.strengths.z, (reference_row & 1) != 0);
    let modulation = max(0.0, 1.0 + style.strengths.x * noise(q)) * rows;
    let strength = style.widths.w * pulse(style);
    var result = mix(center, aberrated, strength * style.strengths.y);
    result = overlay(result, style.filler, strength * modulation, false);
    let edge = inner_band(q, id, style.widths.y * scale);
    return overlay(result, style.edge, strength * modulation * edge, false);
}
@fragment fn composite(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let q = vec2<i32>(pixel.xy);
    let scene = textureLoad(source, q, 0);
    let id = id_at(q);
    if id != 0u {
        let style = styles[id];
        if style.strengths.w == 0.0 || style.widths.w == 0.0 || pulse(style) == 0.0 { return scene; }
        return vec4<f32>(decoded(fill(q, id, encoded(scene.rgb), style)), scene.a);
    }
    let best = outline(q);
    if best.id == 0u { return scene; }
    let style = styles[best.id];
    let a = pulse(style) * coverage(best.distance, style.widths.x * WORK_HEIGHT / REFERENCE_HEIGHT);
    if a * style.outer.a == 0.0 { return scene; }
    return vec4<f32>(decoded(overlay(encoded(scene.rgb), style.outer, a, style.pulse.z != 0u)), scene.a);
}
