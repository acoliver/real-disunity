//! Shared values of `ParticleSystem` and `ParticleSystemRenderer`: animation curves,
//! min-max curves and gradients, and emission bursts.

use crate::{SerializedError, object::ObjectReader};

fn invalid(what: &'static str, value: i32) -> SerializedError {
    SerializedError::InvalidEnum { what, value }
}

/// One key of an animation curve: 28 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub weighted_mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

impl Keyframe {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            time: r.f32()?,
            value: r.f32()?,
            in_slope: r.f32()?,
            out_slope: r.f32()?,
            weighted_mode: r.i32()?,
            in_weight: r.f32()?,
            out_weight: r.f32()?,
        })
    }
}

/// An animation curve: its keys, then three words of wrap mode and rotation order.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationCurve {
    pub keys: Vec<Keyframe>,
    pub pre_infinity: i32,
    pub post_infinity: i32,
    pub rotation_order: i32,
}

impl AnimationCurve {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            keys: r.array("animation curve key", 28, Keyframe::read)?,
            pre_infinity: r.i32()?,
            post_infinity: r.i32()?,
            rotation_order: r.i32()?,
        })
    }
}

/// A value sampled between a maximum and a minimum, each either a constant or a curve.
/// `mode` 0 is constant, 1 is a curve, 2 is random between two curves, and 3 is random between two constants.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxCurve {
    pub mode: i32,
    pub scalar_max: f32,
    pub scalar_min: f32,
    pub max_curve: AnimationCurve,
    pub min_curve: AnimationCurve,
}

impl MinMaxCurve {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let mode = r.i32()?;
        if !(0..=3).contains(&mode) {
            return Err(invalid("MinMaxCurve mode", mode));
        }
        Ok(Self {
            mode,
            scalar_max: r.f32()?,
            scalar_min: r.f32()?,
            max_curve: AnimationCurve::read(r)?,
            min_curve: AnimationCurve::read(r)?,
        })
    }
}

/// A gradient stored as eight colour keys and eight alpha keys, with counts of the keys
/// in use. Times are quantized to `u16` over 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub colors: [[f32; 4]; 8],
    pub color_times: [u16; 8],
    pub alpha_times: [u16; 8],
    pub mode: u8,
    pub color_space: i8,
    pub color_key_count: u8,
    pub alpha_key_count: u8,
}

impl Gradient {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let mut colors = [[0.0; 4]; 8];
        for color in &mut colors {
            *color = r.floats()?;
        }
        let mut color_times = [0; 8];
        for time in &mut color_times {
            *time = r.u16()?;
        }
        let mut alpha_times = [0; 8];
        for time in &mut alpha_times {
            *time = r.u16()?;
        }
        let mode = r.u8()?;
        if mode > 2 {
            return Err(invalid("Gradient mode", i32::from(mode)));
        }
        let value = Self {
            colors,
            color_times,
            alpha_times,
            mode,
            color_space: r.i8()?,
            color_key_count: r.u8()?,
            alpha_key_count: r.u8()?,
        };
        r.align()?;
        Ok(value)
    }
}

/// A colour sampled between a maximum and a minimum, each a constant colour or a gradient.
/// `mode` 0 is a colour, 1 a gradient, 2 random between two colours, 3 random between two
/// gradients, and 4 a random colour from a gradient.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxGradient {
    pub mode: i32,
    pub min_color: [f32; 4],
    pub max_color: [f32; 4],
    pub max_gradient: Gradient,
    pub min_gradient: Gradient,
}

impl MinMaxGradient {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let mode = r.i32()?;
        if !(0..=4).contains(&mode) {
            return Err(invalid("MinMaxGradient mode", mode));
        }
        Ok(Self {
            mode,
            min_color: r.floats()?,
            max_color: r.floats()?,
            max_gradient: Gradient::read(r)?,
            min_gradient: Gradient::read(r)?,
        })
    }
}

/// One burst of an emission module: at `time`, emit `count` particles, `cycles` times,
/// spaced by `interval`, with `probability` of happening.
#[derive(Clone, Debug, PartialEq)]
pub struct Burst {
    pub time: f32,
    pub count: MinMaxCurve,
    pub cycles: i32,
    pub interval: f32,
    pub probability: f32,
}

impl Burst {
    pub fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Ok(Self {
            time: r.f32()?,
            count: MinMaxCurve::read(r)?,
            cycles: r.i32()?,
            interval: r.f32()?,
            probability: r.f32()?,
        })
    }
}

/// A burst list: a count, then one burst per entry.
pub fn read_bursts(r: &mut ObjectReader<'_>) -> Result<Vec<Burst>, SerializedError> {
    r.array("burst", 60, Burst::read)
}
