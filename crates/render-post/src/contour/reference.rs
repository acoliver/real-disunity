//! CPU equations for the integer-mask composite. Coordinates are pixel centres, y down.
use worldrunner_render_plan::{SceneContourBlend, SceneContourFill};

pub fn pulse(time_ms: u32, period_ms: u32, power: f64) -> f64 {
    if period_ms == 0 {
        return 1.0;
    }
    let phase = f64::from(time_ms % period_ms) / f64::from(period_ms);
    ((1.0 - (std::f64::consts::TAU * phase).cos()) * 0.5).powf(power)
}

pub fn radius(size_micro: u32, working_height: u32, reference_height: u32) -> f64 {
    f64::from(size_micro) / 1_000_000.0 * f64::from(working_height) / f64::from(reference_height)
}

/// Zero participates: a half-covered zero/nonzero edge resolves to zero.
pub fn majority(samples: &[u8]) -> u8 {
    let mut counts = [0_u32; 256];
    for &id in samples {
        counts[usize::from(id)] += 1;
    }
    let mut best = 0;
    for id in 1..256 {
        if counts[id] > counts[best] {
            best = id;
        }
    }
    u8::try_from(best).expect("ID table index")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seed {
    pub id: u8,
    pub pixel: [i32; 2],
    pub radius: f64,
}

fn distance(q: [i32; 2], p: [i32; 2]) -> f64 {
    (f64::from(q[0] - p[0]).powi(2) + f64::from(q[1] - p[1]).powi(2)).sqrt()
}

pub fn winner(q: [i32; 2], seeds: &[Seed]) -> Option<Seed> {
    seeds
        .iter()
        .copied()
        .filter(|p| p.id != 0 && distance(q, p.pixel) <= p.radius)
        .min_by(|a, b| {
            distance(q, a.pixel)
                .total_cmp(&distance(q, b.pixel))
                .then_with(|| a.id.cmp(&b.id))
                .then_with(|| a.pixel.cmp(&b.pixel))
        })
}

/// One-pixel smoothstep centred on the eligible disk boundary. Eligibility remains d <= r.
pub fn coverage(distance: f64, radius: f64) -> f64 {
    let t = (radius - distance + 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn overlay(
    scene: [f64; 4],
    color: [f64; 4],
    strength: f64,
    blend: SceneContourBlend,
) -> [f64; 4] {
    let a = (color[3] * strength).clamp(0.0, 1.0);
    if a == 0.0 {
        return scene;
    }
    let mut output = scene;
    for channel in 0..3 {
        output[channel] = match blend {
            SceneContourBlend::AlphaOver => (1.0 - a) * scene[channel] + a * color[channel],
            SceneContourBlend::Additive => scene[channel] + a * color[channel],
        };
    }
    output
}

/// Symmetric discrete hash distribution in [-1,1], mean zero over its 65536 outputs.
pub fn grain(pixel: [u32; 2], time_ms: u32) -> f64 {
    let mut hash = pixel[0].wrapping_mul(1_664_525)
        ^ pixel[1].wrapping_mul(1_013_904_223)
        ^ time_ms.wrapping_mul(747_796_405);
    hash = (hash ^ (hash >> 16)).wrapping_mul(2_246_822_519);
    f64::from(hash & 65_535) * (2.0 / 65_535.0) - 1.0
}

pub fn modulation(noise: f64, grain: f64, reference_row: u32, interlacing: f64) -> f64 {
    (1.0 + grain * noise).max(0.0)
        * if reference_row.is_multiple_of(2) {
            1.0
        } else {
            1.0 - interlacing
        }
}

pub fn aberrated(center: [f64; 4], displaced: [[f64; 4]; 2], ids: [u8; 2], id: u8) -> [f64; 4] {
    let mut result = center;
    if ids[0] == id {
        result[0] = displaced[0][0];
    }
    if ids[1] == id {
        result[2] = displaced[1][2];
    }
    result
}

/// `aberrated` already enforces same-ID displaced samples. `modulation` includes grain/rows.
pub fn fill(
    scene: [f64; 4],
    aberrated: [f64; 4],
    edge: f64,
    modulation: f64,
    fill: SceneContourFill,
) -> [f64; 4] {
    let strength = f64::from(fill.effect_strength_micro) / 1_000_000.0;
    if strength == 0.0 {
        return scene;
    }
    let aberration = strength * f64::from(fill.aberration_strength_micro) / 1_000_000.0;
    let mut result = scene;
    for c in 0..3 {
        result[c] += aberration * (aberrated[c] - result[c]);
    }
    result = overlay(
        result,
        fill.filler_color_micro.map(|v| f64::from(v) / 1_000_000.0),
        strength * modulation,
        SceneContourBlend::AlphaOver,
    );
    overlay(
        result,
        fill.edge_color_micro.map(|v| f64::from(v) / 1_000_000.0),
        strength * modulation * edge,
        SceneContourBlend::AlphaOver,
    )
}

/// Integer-valued texel coordinates, retained in f64 for the arithmetic reference.
pub fn map_id(center: [f64; 2], render: [u32; 2], post: [u32; 2], jitter: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|axis| {
        (center[axis] * f64::from(render[axis]) / f64::from(post[axis]) + jitter[axis]).floor()
    })
}
