struct FullscreenVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> FullscreenVertex {
    let uv = vec2<f32>(f32(index & 1u), f32(index >> 1u)) * 2.0;
    return FullscreenVertex(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

@group(0) @binding(0) var input_image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
@group(1) @binding(0) var<uniform> blur_stride: vec4<f32>;

@fragment
fn downsample(input: FullscreenVertex) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(input_image));
    let footprint = abs(dpdx(input.uv) + dpdy(input.uv));
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let offset = (vec2<f32>(f32(x), f32(y)) - 1.5) * 0.25 * footprint;
            let pixel = clamp(vec2<i32>((input.uv + offset) * size), vec2<i32>(0), vec2<i32>(size) - 1);
            sum += textureLoad(input_image, pixel, 0);
        }
    }
    return sum * (1.0 / 16.0);
}

@fragment
fn gaussian(input: FullscreenVertex) -> @location(0) vec4<f32> {
    var sum = textureSampleLevel(input_image, image_sampler, input.uv, 0.0);
    var weights = 1.0;
    for (var i = 1; i <= 16; i++) {
        let distance = f32(i) * (3.0 / 16.0);
        let weight = exp(-0.5 * distance * distance);
        let offset = f32(i) * blur_stride.xy;
        sum += weight * (textureSampleLevel(input_image, image_sampler, input.uv - offset, 0.0)
            + textureSampleLevel(input_image, image_sampler, input.uv + offset, 0.0));
        weights += 2.0 * weight;
    }
    return sum / weights;
}

@fragment
fn present(input: FullscreenVertex) -> @location(0) vec4<f32> {
    return textureSample(input_image, image_sampler, input.uv);
}
