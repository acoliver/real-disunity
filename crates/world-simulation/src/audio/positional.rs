//! Listener poses and the gains a positional voice receives.
//!
//! Positions are in the engine scene frame: right-handed, Z-up, metres. Every computation is
//! written as explicit `f32` component arithmetic in a fixed order using only IEEE basic
//! operations, `sqrt`, `min`, `max` and `clamp`, so a game that logs these functions gets the
//! exact bits the mixer applies on every platform.

use super::AudioError;
use glam::Vec3;

/// Largest magnitude of any listener or source position component, in metres (2^24). It keeps
/// every difference, square and sum below finite `f32` range.
pub const MAX_POSITION: f32 = 16_777_216.0;

/// Below this distance in metres a constant-power source pans to the centre.
const CENTRE_DISTANCE: f32 = 0.01;

/// Output frames over which a voice moves from its current gains to new target gains. The
/// time this takes depends on the output rate: 5.3 ms at 48 kHz, 0.67 ms at 384 kHz.
pub const RAMP_FRAMES: u16 = 256;

/// A validated listener pose. Only the position and the derived unit right vector are kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    position: [f32; 3],
    right: [f32; 3],
}

/// Distance attenuation with validated parameters. All gains are linear; decibel conversion
/// is the caller's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attenuation(Model);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Model {
    InverseDistance {
        unit_gain: f32,
        unit_size: f32,
        max_distance: f32,
        max_gain: f32,
    },
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panning {
    /// `[sqrt((1 - x) / 2), sqrt((1 + x) / 2)]` with `x` the cosine between the source
    /// direction and the listener's right. A source within 1 cm of the listener pans to the centre.
    ConstantPower,
    /// The same gain on both channels.
    Centre,
}

/// Where a positional voice is and how it is heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Positional {
    pub position: Vec3,
    pub attenuation: Attenuation,
    pub panning: Panning,
}

impl Listener {
    /// Builds a listener from its position, view direction and world up. `right` is
    /// `forward x up`, normalised. Refuses (`InvalidListener`) a non-finite component, a
    /// position component beyond `MAX_POSITION`, and forward and up that are zero or within
    /// about 0.06 degrees of parallel.
    pub fn new(position: Vec3, forward: Vec3, up: Vec3) -> Result<Self, AudioError> {
        if !position.is_finite() || !forward.is_finite() || !up.is_finite() {
            return Err(AudioError::InvalidListener);
        }
        if !within_bound(position) {
            return Err(AudioError::InvalidListener);
        }
        let [fx, fy, fz] = forward.to_array();
        let [ux, uy, uz] = up.to_array();
        let cx = fy * uz - fz * uy;
        let cy = fz * ux - fx * uz;
        let cz = fx * uy - fy * ux;
        let c2 = (cx * cx + cy * cy) + cz * cz;
        let f2 = (fx * fx + fy * fy) + fz * fz;
        let u2 = (ux * ux + uy * uy) + uz * uz;
        let finite = c2.is_finite() && f2.is_finite() && u2.is_finite();
        if !finite || c2 <= 0.0 || c2 < (1e-6 * f2) * u2 {
            return Err(AudioError::InvalidListener);
        }
        let len = c2.sqrt();
        Ok(Self {
            position: position.to_array(),
            right: [cx / len, cy / len, cz / len],
        })
    }

    /// Distance from the listener to `position`, as `((dx*dx + dy*dy) + dz*dz).sqrt()`.
    /// Refuses (`InvalidPosition`) a non-finite component or one beyond `MAX_POSITION`.
    pub fn distance(&self, position: Vec3) -> Result<f32, AudioError> {
        check_position(position)?;
        let [dx, dy, dz] = self.offset(position);
        Ok(((dx * dx + dy * dy) + dz * dz).sqrt())
    }

    /// Exactly the per-channel gains the mixer targets for `source`.
    pub fn gains(&self, source: &Positional) -> Result<[f32; 2], AudioError> {
        check_position(source.position)?;
        Ok(self.checked_gains(source))
    }

    /// `gains` for a source whose position has already passed `check_position`.
    pub(super) fn checked_gains(&self, source: &Positional) -> [f32; 2] {
        let [dx, dy, dz] = self.offset(source.position);
        let distance = ((dx * dx + dy * dy) + dz * dz).sqrt();
        let gain = source.attenuation.gain(distance);
        match source.panning {
            Panning::Centre => [gain, gain],
            Panning::ConstantPower => {
                let [rx, ry, rz] = self.right;
                let x = if distance < CENTRE_DISTANCE {
                    0.0
                } else {
                    (((dx * rx + dy * ry) + dz * rz) / distance).clamp(-1.0, 1.0)
                };
                [
                    gain * ((1.0 - x) * 0.5).sqrt(),
                    gain * ((1.0 + x) * 0.5).sqrt(),
                ]
            }
        }
    }

    fn offset(&self, position: Vec3) -> [f32; 3] {
        let [lx, ly, lz] = self.position;
        [position.x - lx, position.y - ly, position.z - lz]
    }
}

impl Attenuation {
    /// No distance attenuation: gain 1 at every distance.
    pub const FLAT: Self = Self(Model::Flat);

    /// Inverse-distance attenuation. Refuses (`InvalidAttenuation`), in this order, a unit
    /// gain or maximum gain that is not finite in 0..=16, and a unit size or maximum distance
    /// that is not finite and positive.
    pub fn inverse_distance(
        unit_gain: f32,
        unit_size: f32,
        max_distance: f32,
        max_gain: f32,
    ) -> Result<Self, AudioError> {
        let gain_ok = |gain: f32| gain.is_finite() && gain.is_sign_positive() && gain <= 16.0;
        let size_ok = |size: f32| size.is_finite() && size > 0.0;
        if !gain_ok(unit_gain)
            || !gain_ok(max_gain)
            || !size_ok(unit_size)
            || !size_ok(max_distance)
        {
            return Err(AudioError::InvalidAttenuation);
        }
        Ok(Self(Model::InverseDistance {
            unit_gain,
            unit_size,
            max_distance,
            max_gain,
        }))
    }

    /// The linear gain at `distance`, which must be finite and nonnegative, as
    /// `Listener::distance` returns. For a given distance this is bit-identical to the
    /// expression `min(unit_gain / (d / unit_size + 1e-5), max_gain) * max(1 - d / max_distance, 0)`
    /// evaluated in that order.
    ///
    /// # Panics
    ///
    /// On a negative or non-finite distance, which only a caller bug can produce.
    pub fn gain(&self, distance: f32) -> f32 {
        assert!(
            distance.is_finite() && distance >= 0.0,
            "attenuation distance must be finite and nonnegative: {distance}"
        );
        match self.0 {
            Model::Flat => 1.0,
            Model::InverseDistance {
                unit_gain,
                unit_size,
                max_distance,
                max_gain,
            } => {
                let inverse = unit_gain / (distance / unit_size + 1e-5);
                inverse.min(max_gain) * (1.0 - distance / max_distance).max(0.0)
            }
        }
    }
}

fn within_bound(position: Vec3) -> bool {
    position.abs().max_element() <= MAX_POSITION
}

/// Refuses (`InvalidPosition`) a nonfinite component or one beyond `MAX_POSITION`.
pub(super) fn check_position(position: Vec3) -> Result<(), AudioError> {
    if !position.is_finite() || !within_bound(position) {
        return Err(AudioError::InvalidPosition);
    }
    Ok(())
}

/// A positional voice's source and its gain ramp. Lives inline in `Voice`, so render
/// allocates nothing.
pub(super) struct PositionalState {
    source: Positional,
    from: [f32; 2],
    target: [f32; 2],
    /// Frames rendered since the last retarget, `0..=RAMP_FRAMES`; `RAMP_FRAMES` means settled.
    k: u16,
}

impl PositionalState {
    /// Starts settled at `gains`: from = target = gains, k = `RAMP_FRAMES`.
    pub(super) fn new(source: Positional, gains: [f32; 2]) -> Self {
        Self {
            source,
            from: gains,
            target: gains,
            k: RAMP_FRAMES,
        }
    }

    pub(super) fn source(&self) -> &Positional {
        &self.source
    }

    /// Replaces the source position. The caller has validated it.
    pub(super) fn set_position(&mut self, position: Vec3) {
        self.source.position = position;
    }

    pub(super) fn retarget(&mut self, gains: [f32; 2]) {
        if gains[0].to_bits() == self.target[0].to_bits()
            && gains[1].to_bits() == self.target[1].to_bits()
        {
            return;
        }
        self.from = self.current();
        self.target = gains;
        self.k = 0;
    }

    pub(super) fn apply(&mut self, sample: [f32; 2]) -> [f32; 2] {
        if self.k < RAMP_FRAMES {
            self.k += 1;
        }
        let gains = self.current();
        match self.source.panning {
            Panning::ConstantPower => {
                let mono = (sample[0] + sample[1]) * 0.5;
                [mono * gains[0], mono * gains[1]]
            }
            Panning::Centre => [sample[0] * gains[0], sample[1] * gains[1]],
        }
    }

    fn current(&self) -> [f32; 2] {
        if self.k == RAMP_FRAMES {
            return self.target;
        }
        let t = f32::from(self.k) / f32::from(RAMP_FRAMES);
        std::array::from_fn(|channel| {
            let d = self.target[channel] - self.from[channel];
            let p = d * t;
            self.from[channel] + p
        })
    }
}
