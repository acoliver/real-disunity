//! Test-only scalar specification of the independently authored post filters.

#[derive(Clone)]
pub(super) struct Image {
    pub size: [u16; 2],
    pub pixels: Vec<[f32; 4]>,
}
impl Image {
    pub fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let x = u16::try_from(x.clamp(0, i32::from(self.size[0]) - 1)).unwrap();
        let y = u16::try_from(y.clamp(0, i32::from(self.size[1]) - 1)).unwrap();
        self.pixels[usize::from(y) * usize::from(self.size[0]) + usize::from(x)]
    }
    pub fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let axis = |i: usize| {
            let p = (uv[i] * f32::from(self.size[i]) - 0.5).clamp(0.0, f32::from(self.size[i] - 1));
            let base = (0..self.size[i])
                .rev()
                .find(|&v| f32::from(v) <= p)
                .unwrap();
            (i32::from(base), p - f32::from(base))
        };
        let (x, fx) = axis(0);
        let (y, fy) = axis(1);
        let a = blend(self.at(x, y), self.at(x + 1, y), fx);
        let b = blend(self.at(x, y + 1), self.at(x + 1, y + 1), fx);
        blend(a, b, fy)
    }
    pub fn render(size: [u16; 2], f: impl Fn([f32; 2]) -> [f32; 4]) -> Self {
        let mut pixels = Vec::new();
        for y in 0..size[1] {
            for x in 0..size[0] {
                pixels.push(f([
                    (f32::from(x) + 0.5) / f32::from(size[0]),
                    (f32::from(y) + 0.5) / f32::from(size[1]),
                ]));
            }
        }
        Self { size, pixels }
    }
}
fn blend(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
}

pub(super) fn prefilter(c: [f32; 4], threshold: f32, knee: f32) -> [f32; 4] {
    let rgb: [f32; 3] = std::array::from_fn(|i| if c[i].is_finite() { c[i].max(0.0) } else { 0.0 });
    let peak = rgb.into_iter().fold(0.0_f32, f32::max);
    let radius = threshold * knee;
    let mut excess = (peak - threshold).max(0.0);
    if radius > 0.0 {
        let ramp = (peak - threshold + radius).clamp(0.0, 2.0 * radius);
        excess = excess.max(ramp * ramp / (4.0 * radius));
    }
    let scale = if peak > 0.0 { excess / peak } else { 0.0 };
    [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale, 1.0]
}

pub(super) fn tent(image: &Image, uv: [f32; 2]) -> [f32; 4] {
    let mut sum = [0.0; 4];
    for y in -1_i16..=1 {
        for x in -1_i16..=1 {
            let wx = if x == 0 { 2.0 } else { 1.0 };
            let wy = if y == 0 { 2.0 } else { 1.0 };
            let c = image.sample([
                uv[0] + f32::from(x) / f32::from(image.size[0]),
                uv[1] + f32::from(y) / f32::from(image.size[1]),
            ]);
            for i in 0..3 {
                sum[i] += c[i] * (wx * wy / 16.0);
            }
        }
    }
    sum[3] = 1.0;
    sum
}
pub(super) fn upsample(high: &Image, low: &Image, uv: [f32; 2]) -> [f32; 4] {
    let mut c = blend(high.sample(uv), tent(low, uv), 0.5);
    c[3] = 1.0;
    c
}
pub(super) fn luma(c: [f32; 4], transfer: crate::FxaaLuminance) -> f32 {
    let v = (c[0] + 2.0 * c[1] + c[2]) * 0.25;
    match transfer {
        crate::FxaaLuminance::Green => c[1],
        crate::FxaaLuminance::Linear => v,
        crate::FxaaLuminance::Srgb if v <= 0.003_130_8 => v * 12.92,
        crate::FxaaLuminance::Srgb => 1.055 * v.powf(1.0 / 2.4) - 0.055,
    }
}
pub(super) fn fxaa(image: &Image, uv: [f32; 2], amount: f32) -> [f32; 4] {
    fxaa_quality(image, uv, amount, crate::FxaaQuality::default())
}
struct EdgeMeasure {
    minimum: f32,
    maximum: f32,
    gradient: [f32; 2],
}

fn measure_fxaa_edge(
    image: &Image,
    uv: [f32; 2],
    transfer: crate::FxaaLuminance,
    center_luma: f32,
) -> EdgeMeasure {
    let mut measure = EdgeMeasure {
        minimum: center_luma,
        maximum: center_luma,
        gradient: [0.0; 2],
    };
    for y in -1_i16..=1 {
        for x in -1_i16..=1 {
            let value = luma(
                image.sample([
                    uv[0] + f32::from(x) / f32::from(image.size[0]),
                    uv[1] + f32::from(y) / f32::from(image.size[1]),
                ]),
                transfer,
            );
            measure.minimum = measure.minimum.min(value);
            measure.maximum = measure.maximum.max(value);
            measure.gradient[0] += value * f32::from(x) * if y == 0 { 2.0 } else { 1.0 };
            measure.gradient[1] += value * f32::from(y) * if x == 0 { 2.0 } else { 1.0 };
        }
    }
    measure
}

pub(super) fn fxaa_quality(
    image: &Image,
    uv: [f32; 2],
    amount: f32,
    q: crate::FxaaQuality,
) -> [f32; 4] {
    let center = image.sample(uv);
    if q.kernel == crate::FxaaKernel::SecondDifference {
        return second_difference(image, uv, amount, q);
    }
    let center_luma = luma(center, q.luminance);
    let edge = measure_fxaa_edge(image, uv, q.luminance, center_luma);
    let norm = edge.gradient[0].abs().max(edge.gradient[1].abs());
    let relative = if q.edge_threshold.to_bits() == 0.1_f32.to_bits() {
        edge.maximum / 10.0
    } else {
        edge.maximum * q.edge_threshold
    };
    if edge.maximum - edge.minimum <= q.minimum_threshold.max(relative) || norm == 0.0 {
        return center;
    }
    let delta = [
        -edge.gradient[1] / norm * 1.5 / f32::from(image.size[0]),
        edge.gradient[0] / norm * 1.5 / f32::from(image.size[1]),
    ];
    let negative = image.sample([uv[0] - delta[0], uv[1] - delta[1]]);
    let positive = image.sample([uv[0] + delta[0], uv[1] + delta[1]]);
    let filtered = std::array::from_fn(|i| center[i] * 0.5 + (negative[i] + positive[i]) * 0.25);
    let mut result = blend(center, filtered, amount * q.subpixel_blend);
    result[3] = center[3];
    result
}

fn second_difference(
    image: &Image,
    uv: [f32; 2],
    amount: f32,
    quality: crate::FxaaQuality,
) -> [f32; 4] {
    // The shader loads exact texels for direction scores. UV interpolation can
    // perturb otherwise equal scores and incorrectly change the tie-selected axis.
    let pixel: [i32; 2] = std::array::from_fn(|axis| {
        i32::from(
            (0..image.size[axis])
                .rev()
                .find(|&v| f32::from(v) <= uv[axis] * f32::from(image.size[axis]))
                .unwrap(),
        )
    });
    let center = image.at(pixel[0], pixel[1]);
    let sample = |x: i16, y: i16| {
        luma(
            image.at(pixel[0] + i32::from(x), pixel[1] + i32::from(y)),
            quality.luminance,
        )
    };
    let middle = luma(center, quality.luminance);
    let [north, south, east, west] = [sample(0, -1), sample(0, 1), sample(1, 0), sample(-1, 0)];
    let [nw, ne, sw, se] = [sample(-1, -1), sample(1, -1), sample(-1, 1), sample(1, 1)];
    let values = [middle, north, south, east, west, nw, ne, sw, se];
    let minimum = values.into_iter().fold(f32::INFINITY, f32::min);
    let maximum = values.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let range = maximum - minimum;
    if range == 0.0 || range < (quality.edge_threshold * maximum).max(quality.minimum_threshold) {
        return center;
    }
    let horizontal = (north + south - 2.0 * middle).abs() * 2.0
        + (nw + se - 2.0 * middle).abs()
        + (ne + sw - 2.0 * middle).abs();
    let vertical = (east + west - 2.0 * middle).abs() * 2.0
        + (nw + se - 2.0 * middle).abs()
        + (ne + sw - 2.0 * middle).abs();
    let axis = usize::from(horizontal >= vertical);
    let mut before = uv;
    let mut after = uv;
    before[axis] -= 1.5 / f32::from(image.size[axis]);
    after[axis] += 1.5 / f32::from(image.size[axis]);
    let negative = image.sample(before);
    let positive = image.sample(after);
    let directional = std::array::from_fn(|i| center[i] * 0.5 + (negative[i] + positive[i]) * 0.25);
    let avg = (2.0 * (north + south + east + west) + nw + ne + sw + se) / 12.0;
    let weight = quality.subpixel_blend * ((avg - middle).abs() / range).clamp(0.0, 1.0);
    let smoothed = blend(directional, [avg; 4], weight);
    let mut result = blend(center, smoothed, amount);
    result[3] = center[3];
    result
}

pub(super) fn half_bits(value: f32) -> u16 {
    assert!(value.is_finite() && (0.0..=65504.0).contains(&value));
    let decode = |bits: u16| crate::tone_map_gpu_tests::half(&bits.to_le_bytes());
    let mut low = 0_u16;
    let mut high = 0x7bff_u16;
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if decode(middle) <= f64::from(value) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    if low == 0x7bff {
        return low;
    }
    let below = f64::from(value) - decode(low);
    let above = decode(low + 1) - f64::from(value);
    if above < below || (above.total_cmp(&below).is_eq() && low % 2 == 1) {
        low + 1
    } else {
        low
    }
}

#[test]
fn reference_preserves_constants_and_prefilter_contract() {
    let image = Image {
        size: [4, 4],
        pixels: vec![[0.25, 0.5, 0.75, 1.0]; 16],
    };
    assert_eq!(
        tent(&image, [0.5, 0.5]).map(f32::to_bits),
        image.pixels[0].map(f32::to_bits)
    );
    assert_eq!(
        upsample(&image, &image, [0.5, 0.5]).map(f32::to_bits),
        image.pixels[0].map(f32::to_bits)
    );
    assert_eq!(
        fxaa(&image, [0.5, 0.5], 1.0).map(f32::to_bits),
        image.pixels[0].map(f32::to_bits)
    );
    for (v, expected) in [(0.25, 0.0), (0.75, 0.03125), (1.0, 0.125), (2.0, 1.0)] {
        assert_eq!(
            prefilter([v; 4], 1.0, 0.5).map(f32::to_bits),
            [expected, expected, expected, 1.0_f32].map(f32::to_bits)
        );
    }
    assert_eq!(
        prefilter([f32::NAN, -1.0, f32::INFINITY, 0.0], 0.0, 0.0).map(f32::to_bits),
        [0.0, 0.0, 0.0, 1.0_f32].map(f32::to_bits)
    );
}

#[test]
fn green_luminance_vectors_use_only_the_green_channel() {
    for (rgb, expected) in [
        ([1.0, 0.0, 0.0, 1.0], 0.0_f32),
        ([0.0, 1.0, 0.0, 1.0], 1.0),
        ([0.0, 0.0, 1.0, 1.0], 0.0),
        ([0.875, 0.25, 0.625, 0.125], 0.25),
    ] {
        assert_eq!(
            luma(rgb, crate::FxaaLuminance::Green).to_bits(),
            expected.to_bits()
        );
    }
}
