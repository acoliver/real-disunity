//! Shared values of `ParticleSystem` and `ParticleSystemRenderer`: animation curves,
//! min-max curves and gradients, and emission bursts.

use crate::{SerializedError, object::ObjectReader};

fn not_implemented() -> SerializedError {
    SerializedError::InvalidEnum {
        what: "particle layout",
        value: 0,
    }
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
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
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
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
    }
}

/// A value sampled between a maximum and a minimum, each either a constant or a curve.
/// `mode` 0 uses the constants, 1 uses curves, 2 uses constants and curves, 3 uses curves.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxCurve {
    pub mode: i32,
    pub scalar_max: f32,
    pub scalar_min: f32,
    pub max_curve: AnimationCurve,
    pub min_curve: AnimationCurve,
}

impl MinMaxCurve {
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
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
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
    }
}

/// A colour sampled between a maximum and a minimum, each a constant colour or a gradient.
/// `mode` 0 uses the constants, 1 uses gradients, 2 uses constants and gradients, 3 uses
/// gradients, 4 is a random choice between the two constants.
#[derive(Clone, Debug, PartialEq)]
pub struct MinMaxGradient {
    pub mode: i32,
    pub max_color: [f32; 4],
    pub min_color: [f32; 4],
    pub max_gradient: Gradient,
    pub min_gradient: Gradient,
}

impl MinMaxGradient {
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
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
    pub fn read(_r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        Err(not_implemented())
    }
}

pub fn read_bursts(r: &mut ObjectReader<'_>) -> Result<Vec<Burst>, SerializedError> {
    let _ = r;
    Err(not_implemented())
}
