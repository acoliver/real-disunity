@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> bins: array<atomic<u32>, 256>;
struct Exposure { value: f32, initialized: u32, luminance: f32, luminance_initialized: u32 }
@group(0) @binding(2) var<storage, read_write> exposure: Exposure;
struct Frame { delta: f32, reset: u32, initial: f32, pad: f32 }
@group(0) @binding(3) var<uniform> frame: Frame;
override LOG_MIN: f32 = -12.0;
override LOG_MAX: f32 = 12.0;
override LOW: f32 = 0.01;
override HIGH: f32 = 0.99;
override KEY: f32 = 0.18;
override MIN_EXPOSURE: f32 = 0.01;
override MAX_EXPOSURE: f32 = 64.0;
override SPEED_UP: f32 = 3.0;
override SPEED_DOWN: f32 = 1.0;
override FIXED_EXPOSURE: f32 = -1.0;
override PERCENTILE_METER: bool = false;
override BLACK_THRESHOLD: f32 = 0.005;
override PERCENTILE: f32 = 0.575;
override KEY_BIAS: f32 = 1.0;
override ADAPTATION: u32 = 0u;
// Pixels per side of one histogram workgroup's tile: a multiple of the 16x16 workgroup,
// supplied by the dispatch so the two cannot disagree.
override TILE: u32;
fn finite_positive(v: f32) -> f32 {
    let b = bitcast<u32>(v);
    if (b & 0x80000000u) != 0u || (b & 0x7f800000u) == 0x7f800000u { return 0.0; }
    return v;
}
fn pixel_bin(input: vec3<f32>) -> u32 {
    let c = hdr_input_rgb(input);
    let l = dot(vec3<f32>(finite_positive(c.r), finite_positive(c.g), finite_positive(c.b)), vec3<f32>(0.2126, 0.7152, 0.0722));
    if PERCENTILE_METER {
        var bin = 0u;
        if l >= BLACK_THRESHOLD {
            let t = clamp((log2(l) - LOG_MIN) / (LOG_MAX - LOG_MIN), 0.0, 1.0);
            bin = min(u32(t * 255.0 + 1.0), 255u);
        }
        return bin;
    }
    let t = clamp((log2(max(l, exp2(LOG_MIN))) - LOG_MIN) / (LOG_MAX - LOG_MIN), 0.0, 1.0);
    return min(u32(t * 256.0), 255u);
}
// Global atomics on 256 bins serialise whole frames of pixels that share a bin (sky, water).
// Each workgroup counts its tile in workgroup memory and adds every non-zero bin once.
var<workgroup> tile_bins: array<atomic<u32>, 256>;
@compute @workgroup_size(16, 16)
fn histogram(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let size = textureDimensions(source);
    let origin = group.xy * TILE + local.xy;
    for (var y = 0u; y < TILE; y += 16u) {
        for (var x = 0u; x < TILE; x += 16u) {
            let pixel = origin + vec2<u32>(x, y);
            if all(pixel < size) {
                atomicAdd(&tile_bins[pixel_bin(textureLoad(source, pixel, 0).rgb)], 1u);
            }
        }
    }
    workgroupBarrier();
    let count = atomicLoad(&tile_bins[index]);
    if count != 0u { atomicAdd(&bins[index], count); }
}
fn measured_luminance(position: f32) -> f32 {
    return exp2((position - 1.0) / 256.0 * (LOG_MAX - LOG_MIN) + LOG_MIN);
}
fn curve_exposure(l: f32) -> f32 {
    // Krawczyk, Myszkowski and Seidel (2005), Perceptual effects in real-time tone mapping.
    let key = (1.03 - 2.0 / (2.0 + log(l + 1.0) / log(10.0))) * KEY_BIAS;
    return max(key / l, MIN_EXPOSURE);
}
fn percentile_step(position: f32) {
    var l = measured_luminance(position);
    if ADAPTATION == 1u {
        var previous = exposure.luminance;
        if exposure.luminance_initialized == 0u || frame.reset != 0u { previous = l; }
        let speed = select(SPEED_DOWN, SPEED_UP, l > previous);
        l = mix(previous, l, 1.0 - exp(-speed * frame.delta));
        exposure.luminance = l;
        exposure.luminance_initialized = 1u;
    }
    if ADAPTATION != 1u { exposure.luminance_initialized = 0u; }
    let desired = curve_exposure(l);
    var value = desired;
    if ADAPTATION == 0u {
        var previous = exposure.value;
        if exposure.initialized == 0u || frame.reset != 0u { previous = clamp(frame.initial, MIN_EXPOSURE, MAX_EXPOSURE); }
        let speed = select(SPEED_DOWN, SPEED_UP, desired > previous);
        value = mix(previous, desired, 1.0 - exp(-speed * frame.delta));
    }
    if ADAPTATION == 2u && frame.delta == 0.0 && exposure.initialized != 0u && frame.reset == 0u { value = exposure.value; }
    exposure.value = value;
    if FIXED_EXPOSURE >= 0.0 { exposure.value = FIXED_EXPOSURE; }
    exposure.initialized = 1u;
}
var<workgroup> cumulative: array<u32, 256>;
var<workgroup> trimmed: array<f32, 256>;
var<workgroup> percentile_position: f32;
// One invocation per bin. Counts are integers, so the parallel prefix sum equals a running
// sum in any order; the trimmed-mean terms are floats and are summed by invocation zero in
// bin order, so the exposure keeps the rounding of a serial sum.
@compute @workgroup_size(256)
fn reduce(@builtin(local_invocation_index) bin: u32) {
    let count = atomicLoad(&bins[bin]);
    cumulative[bin] = count;
    workgroupBarrier();
    for (var offset = 1u; offset < 256u; offset <<= 1u) {
        var earlier = 0u;
        if bin >= offset { earlier = cumulative[bin - offset]; }
        workgroupBarrier();
        cumulative[bin] += earlier;
        workgroupBarrier();
    }
    let through = cumulative[bin];
    let before = through - count;
    let total = cumulative[255];
    if PERCENTILE_METER {
        // Strictly-greater cumulative selection: the one bin whose range holds the rank.
        let rank = u32(f32(total) * PERCENTILE);
        if before <= rank && through > rank {
            percentile_position = f32(bin) + f32(through - rank) / f32(count);
        }
        workgroupBarrier();
        if bin == 0u { percentile_step(percentile_position); }
        return;
    }
    let lo = f32(total) * LOW;
    let hi = f32(total) * HIGH;
    let prefix = f32(before);
    trimmed[bin] = max(0.0, min(prefix + f32(count), hi) - max(prefix, lo));
    workgroupBarrier();
    if bin != 0u { return; }
    var weighted = 0.0;
    var retained = 0.0;
    for (var i = 0u; i < 256u; i++) {
        let weight = trimmed[i];
        weighted += weight * (LOG_MIN + (f32(i) + 0.5) * (LOG_MAX - LOG_MIN) / 256.0);
        retained += weight;
    }
    exposure.luminance_initialized = 0u;
    let desired = clamp(KEY / exp2(weighted / max(retained, 0.000001)), MIN_EXPOSURE, MAX_EXPOSURE);
    var previous = exposure.value;
    if exposure.initialized == 0u || frame.reset != 0u { previous = clamp(frame.initial, MIN_EXPOSURE, MAX_EXPOSURE); }
    let speed = select(SPEED_DOWN, SPEED_UP, desired > previous);
    exposure.value = mix(previous, desired, 1.0 - exp(-speed * frame.delta));
    if FIXED_EXPOSURE >= 0.0 { exposure.value = FIXED_EXPOSURE; }
    exposure.initialized = 1u;
}
