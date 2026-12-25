use glam::Vec3;
use worldrunner_world_simulation::audio::{
    Attenuation, AudioError, Listener, MAX_POSITION, Panning, Positional,
};

const UP: Vec3 = Vec3::Z;

fn level_listener() -> Listener {
    Listener::new(Vec3::ZERO, Vec3::Y, UP).unwrap()
}

fn source(position: Vec3, attenuation: Attenuation, panning: Panning) -> Positional {
    Positional {
        position,
        attenuation,
        panning,
    }
}

fn bits(gains: [f32; 2]) -> [u32; 2] {
    gains.map(f32::to_bits)
}

/// The game's expression, copied so the engine's parity with it is checked by bits.
fn game_gain(distance: f32, volume_db: f32, unit_size: f32, max_distance: f32) -> f32 {
    let inverse = 10_f32.powf(volume_db / 20.0) / (distance / unit_size + 1e-5);
    inverse.min(10_f32.powf(3.0 / 20.0)) * (1.0 - distance / max_distance).max(0.0)
}

#[test]
fn listener_refuses_nonfinite_zero_and_parallel_vectors() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for axis in 0..3 {
            let mut v = Vec3::ONE;
            v[axis] = bad;
            for (position, forward, up) in [
                (v, Vec3::Y, UP),
                (Vec3::ZERO, v, UP),
                (Vec3::ZERO, Vec3::Y, v),
            ] {
                assert_eq!(
                    Listener::new(position, forward, up),
                    Err(AudioError::InvalidListener),
                    "{position} {forward} {up}"
                );
            }
        }
    }
    for (forward, up) in [
        (Vec3::ZERO, UP),
        (Vec3::Y, Vec3::ZERO),
        (UP, UP),
        (Vec3::new(0.0, 1e-4, 1.0), UP),
    ] {
        assert_eq!(
            Listener::new(Vec3::ZERO, forward, up),
            Err(AudioError::InvalidListener),
            "{forward} {up}"
        );
    }
}

#[test]
fn positions_are_bounded_and_the_extremes_give_finite_gains() {
    let beyond = MAX_POSITION.next_up();
    for axis in 0..3 {
        let mut far = Vec3::ZERO;
        far[axis] = beyond;
        assert_eq!(
            Listener::new(far, Vec3::Y, UP),
            Err(AudioError::InvalidListener)
        );
        assert_eq!(
            level_listener().distance(-far),
            Err(AudioError::InvalidPosition)
        );
    }
    let corner = Vec3::splat(MAX_POSITION);
    let listener = Listener::new(-corner, Vec3::Y, UP).unwrap();
    let door = Attenuation::inverse_distance(0.5, 2.0, 24.0, 1.4).unwrap();
    let gains = listener
        .gains(&source(corner, door, Panning::ConstantPower))
        .unwrap();
    assert!(gains.iter().all(|gain| gain.is_finite()), "{gains:?}");
    assert!(listener.distance(corner).unwrap().is_finite());
}

#[test]
fn a_pitched_listener_pans_like_a_level_one() {
    let pitched = Listener::new(Vec3::ZERO, Vec3::new(0.0, 0.866_025_4, -0.5), UP).unwrap();
    let level = level_listener();
    for position in [Vec3::new(3.0, 0.0, 0.0), Vec3::new(-2.0, 5.0, 1.0)] {
        let positional = source(position, Attenuation::FLAT, Panning::ConstantPower);
        assert_eq!(
            bits(pitched.gains(&positional).unwrap()),
            bits(level.gains(&positional).unwrap()),
            "{position}"
        );
    }
    let steep = 89_f32.to_radians();
    let forward = Vec3::new(0.0, steep.cos(), -steep.sin());
    assert!(Listener::new(Vec3::ZERO, forward, UP).is_ok());
}

#[test]
fn attenuation_refuses_each_invalid_parameter() {
    for gain in [-0.1, -0.0, 16.5, f32::NAN] {
        assert_eq!(
            Attenuation::inverse_distance(gain, 2.0, 24.0, 1.0),
            Err(AudioError::InvalidAttenuation),
            "unit gain {gain}"
        );
        assert_eq!(
            Attenuation::inverse_distance(1.0, 2.0, 24.0, gain),
            Err(AudioError::InvalidAttenuation),
            "max gain {gain}"
        );
    }
    for size in [0.0, -1.0, f32::INFINITY] {
        assert_eq!(
            Attenuation::inverse_distance(1.0, size, 24.0, 1.0),
            Err(AudioError::InvalidAttenuation),
            "unit size {size}"
        );
    }
    for distance in [0.0, f32::NAN] {
        assert_eq!(
            Attenuation::inverse_distance(1.0, 2.0, distance, 1.0),
            Err(AudioError::InvalidAttenuation),
            "max distance {distance}"
        );
    }
}

#[test]
fn inverse_distance_matches_the_game_formula_bit_for_bit() {
    let max_gain = 10_f32.powf(3.0 / 20.0);
    // Door grinds and vent hisses: volume in dB, unit size and max distance in metres.
    for (volume_db, unit_size, max_distance) in [(-5.0, 2.0, 24.0), (-6.0, 10.0, 18.0)] {
        let unit_gain = 10_f32.powf(volume_db / 20.0);
        let model =
            Attenuation::inverse_distance(unit_gain, unit_size, max_distance, max_gain).unwrap();
        for distance in [0.0, 0.5, 1.0, 12.0, 18.0, 24.0, 30.0] {
            assert_eq!(
                model.gain(distance).to_bits(),
                game_gain(distance, volume_db, unit_size, max_distance).to_bits(),
                "{volume_db} dB at {distance} m"
            );
        }
    }
}

#[test]
#[should_panic(expected = "attenuation distance must be finite and nonnegative")]
fn attenuation_gain_refuses_a_negative_distance() {
    let _ = Attenuation::FLAT.gain(-1.0);
}

#[test]
fn distance_uses_the_documented_order() {
    let listener = Listener::new(Vec3::new(0.25, -1.5, 3.0), Vec3::Y, UP).unwrap();
    for position in [
        Vec3::new(10.1, 0.3, -7.7),
        Vec3::new(-0.001, 1234.5, 0.07),
        Vec3::new(3.3, 3.3, -3.3),
    ] {
        let [dx, dy, dz] = [position.x - 0.25, position.y + 1.5, position.z - 3.0];
        assert_eq!(
            listener.distance(position).unwrap().to_bits(),
            ((dx * dx + dy * dy) + dz * dz).sqrt().to_bits(),
            "{position}"
        );
    }
    assert_eq!(
        listener.distance(Vec3::new(0.0, f32::NAN, 0.0)),
        Err(AudioError::InvalidPosition)
    );
}

#[test]
fn constant_power_pans_to_the_converted_right() {
    let listener = level_listener();
    let gains = |position: Vec3| {
        listener
            .gains(&source(position, Attenuation::FLAT, Panning::ConstantPower))
            .unwrap()
    };
    assert_eq!(bits(gains(Vec3::new(5.0, 0.0, 0.0))), bits([0.0, 1.0]));
    assert_eq!(bits(gains(Vec3::new(-5.0, 0.0, 0.0))), bits([1.0, 0.0]));
    let centre = 0.5_f32.sqrt();
    assert_eq!(
        bits(gains(Vec3::new(0.0, 5.0, 0.0))),
        bits([centre, centre])
    );
    assert_eq!(
        bits(gains(Vec3::new(0.005, 0.0, 0.0))),
        bits([centre, centre])
    );
}

#[test]
fn centre_applies_attenuation_to_both_channels() {
    let listener = level_listener();
    let door = Attenuation::inverse_distance(0.5, 2.0, 24.0, 1.4).unwrap();
    let position = Vec3::new(3.0, 4.0, 0.0);
    let gain = door.gain(listener.distance(position).unwrap());
    let gains = listener
        .gains(&source(position, door, Panning::Centre))
        .unwrap();
    assert_eq!(bits(gains), bits([gain, gain]));
}

#[test]
fn gains_refuse_a_nonfinite_source() {
    let positional = source(
        Vec3::new(f32::INFINITY, 0.0, 0.0),
        Attenuation::FLAT,
        Panning::Centre,
    );
    assert_eq!(
        level_listener().gains(&positional),
        Err(AudioError::InvalidPosition)
    );
}
