use super::*;

fn parts() -> SceneLocalLightParts {
    SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters: [0, 0, 1000],
        color: SceneTint::WHITE,
        intensity_micro: 1_000_000,
        range_millimeters: 4000,
        decay_micro: 1_000_000,
        specular_scale_micro: 1_000_000,
        layer_mask: u32::MAX,
    }
}

#[test]
fn local_lights_distance_falloff() {
    for (decay, half) in [(1_000_000, 225.0 / 512.0), (2_000_000, 225.0 / 1024.0)] {
        let light = SceneLocalLight::new(SceneLocalLightParts {
            decay_micro: decay,
            ..parts()
        })
        .unwrap();
        assert_eq!(
            light.distance_attenuation(2.0).to_bits(),
            f64::to_bits(half)
        );
        assert_eq!(light.distance_attenuation(4.0).to_bits(), 0);
        assert_eq!(light.distance_attenuation(5.0).to_bits(), 0);
        assert!(light.distance_attenuation(0.0).is_finite());
    }
}

#[test]
fn local_lights_validate_quantities() {
    for (candidate, field) in [
        (
            SceneLocalLightParts {
                range_millimeters: 0,
                ..parts()
            },
            "local light range",
        ),
        (
            SceneLocalLightParts {
                range_millimeters: MAXIMUM_LOCAL_LIGHT_RANGE_MM + 1,
                ..parts()
            },
            "local light range",
        ),
        (
            SceneLocalLightParts {
                intensity_micro: MAXIMUM_LOCAL_LIGHT_INTENSITY_MICRO + 1,
                ..parts()
            },
            "local light intensity",
        ),
        (
            SceneLocalLightParts {
                decay_micro: MAXIMUM_LOCAL_LIGHT_DECAY_MICRO + 1,
                ..parts()
            },
            "local light decay",
        ),
        (
            SceneLocalLightParts {
                specular_scale_micro: MAXIMUM_LOCAL_LIGHT_SPECULAR_MICRO + 1,
                ..parts()
            },
            "local light specular scale",
        ),
    ] {
        assert!(
            matches!(SceneLocalLight::new(candidate), Err(SceneValidationError::RangeViolation { part, .. }) if part == field)
        );
    }
    assert!(SceneTint::new([SceneTint::MAX_CHANNEL_MICRO + 1, 0, 0]).is_err());
    assert!(
        SceneLocalLight::new(SceneLocalLightParts {
            intensity_micro: 0,
            layer_mask: 0,
            ..parts()
        })
        .is_ok()
    );
}

#[test]
fn local_light_positions_stop_at_eight_kilometres_per_axis() {
    for axis in 0..3 {
        for sign in [-1, 1] {
            let mut candidate = parts();
            candidate.position_millimeters[axis] = sign * 8_000_000;
            assert!(SceneLocalLight::new(candidate).is_ok());
            candidate.position_millimeters[axis] += sign;
            assert!(matches!(
                SceneLocalLight::new(candidate),
                Err(SceneValidationError::RangeViolation {
                    part: "local light position magnitude",
                    ..
                })
            ));
        }
    }
}

#[test]
fn local_lights_validate_cones_and_set_capacity() {
    let direction = SceneDirection::new([0, 0, -1_000_000]).unwrap();
    for (inner, outer, exponent) in [
        (20_000, 20_000, 1),
        (25_000, 20_000, 1),
        (0, 90_001, 1),
        (0, 20_000, 0),
        (0, 20_000, MAXIMUM_LOCAL_LIGHT_ANGULAR_MICRO + 1),
    ] {
        assert!(SceneSpotCone::new(direction, inner, outer, exponent).is_err());
    }
    let cone = SceneSpotCone::new(direction, 0, 90_000, 1_000_000).unwrap();
    let light = SceneLocalLight::new(SceneLocalLightParts {
        kind: SceneLocalLightKind::Spot(cone),
        ..parts()
    })
    .unwrap();
    assert!(SceneLocalLights::new(vec![light; MAXIMUM_LOCAL_LIGHTS]).is_ok());
    assert!(SceneLocalLights::new(vec![light; MAXIMUM_LOCAL_LIGHTS + 1]).is_err());
    assert!(SceneLocalLights::new(vec![]).unwrap().as_slice().is_empty());
}

#[test]
fn local_lights_objects_receive_all_layers_by_default() {
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    assert_eq!(object.light_layer_mask(), u32::MAX);
    assert_eq!(
        object.with_light_layer_mask(1 << 31).light_layer_mask(),
        1 << 31
    );
}
