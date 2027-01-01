use super::*;

fn expected_initial() -> InitialModule {
    InitialModule {
        enabled: true,
        start_lifetime: const_curve(5.0, 2.0),
        start_speed: const_curve(0.0, 1.0),
        start_color: decoded_minmax_gradient(
            0,
            [1.0; 4],
            [1.0, 0.663, 0.525, 0.227],
            &white(),
            &white(),
        ),
        start_size_x: const_curve(7.0, 6.0),
        start_size_y: const_curve(1.0, 1.0),
        start_size_z: const_curve(1.0, 1.0),
        start_rotation_x: const_curve(0.0698, 0.0),
        start_rotation_y: const_curve(std::f32::consts::FRAC_PI_2, 0.0),
        start_rotation_z: const_curve(0.0, std::f32::consts::FRAC_PI_2),
        unknown_field_3: 0.0,
        unknown_field_4: 0,
        max_particles: 700,
        unknown_field_5: [0, 0, 0],
        size_3d: false,
        unknown_initial_value_a: false,
        gravity_modifier: const_curve(0.0, 0.0),
    }
}

fn expected_shape() -> ShapeModule {
    ShapeModule {
        enabled: true,
        shape_type: 5,
        angle: 8.43,
        length: 5.0,
        box_thickness: [0.0, 0.0, 0.0],
        radius_thickness: 1.0,
        donut_radius: 0.2,
        position: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0],
        scale: [2.0, 0.0, 0.0],
        unknown_field_6: [0, 0, 0, 0, 0],
        unknown_field_7: const_curve(1.0, 1.0),
        unknown_field_8: [0; 22],
        unknown_field_9: 257,
        unknown_field_10: [0.0, 0.0, 2.25],
        radius: 1.0,
        unknown_field_11: [0, 0],
        unknown_field_12: const_curve(1.0, 1.0),
        arc: 360.0,
        unknown_field_13: [0, 0],
        unknown_field_14: const_curve(1.0, 1.0),
    }
}

fn expected_emission(spec: &SystemSpec) -> EmissionModule {
    EmissionModule {
        enabled: true,
        rate_over_time: const_curve(55.0, 10.0),
        rate_over_distance: const_curve(0.0, 0.0),
        unknown_field_15: 0,
        bursts: spec
            .bursts
            .iter()
            .map(|b| Burst {
                time: b.time,
                count: decoded_minmax(&b.count),
                cycles: b.cycles,
                interval: b.interval,
                probability: b.probability,
            })
            .collect(),
    }
}

fn expected_size_over_lifetime() -> SizeOverLifetimeModule {
    SizeOverLifetimeModule {
        enabled: true,
        x: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, 1.0, 0.0, 0.0], 0, [0.0, 0.0]),
                key([1.0, 0.0, -2.0, -2.0], 0, [0.0, 0.0]),
            ],
            vec![
                key([0.0, 0.0, 0.0, 1.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 1.0, 0.0], 0, [0.0, 0.0]),
            ],
        )),
        y: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, 0.0, 0.0, 1.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 1.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        z: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, 0.0, 0.0, 1.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 1.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        separate_axes: false,
    }
}

fn expected_rotation_over_lifetime() -> RotationOverLifetimeModule {
    RotationOverLifetimeModule {
        enabled: false,
        x: const_curve(0.0, 0.0),
        y: const_curve(0.0, 0.0),
        z: const_curve(std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_4),
        separate_axes: false,
    }
}

fn expected_color_over_lifetime() -> ColorOverLifetimeModule {
    ColorOverLifetimeModule {
        enabled: true,
        color: decoded_minmax_gradient(
            1,
            [1.0; 4],
            [1.0; 4],
            &{
                let mut g = white();
                g.colors[0] = [0.997, 1.0, 0.816, 0.0];
                g.colors[1] = [1.0, 0.861, 0.684, 0.0];
                g
            },
            &{
                let mut g = white();
                g.colors[0] = [0.997, 1.0, 0.816, 0.0];
                g.colors[1] = [1.0, 0.861, 0.684, 0.0];
                g
            },
        ),
    }
}

fn expected_texture_sheet() -> TextureSheetModule {
    TextureSheetModule {
        enabled: false,
        mode: 0,
        time_mode: 0,
        fps: 30.0,
        frame_over_time: decoded_minmax(&CurveSpec::curved(
            1,
            0.9999,
            0.9999,
            vec![
                key([0.0, 0.0, 0.0, 1.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 1.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        start_frame: const_curve(0.0, 0.0),
        unknown_field_16: 0,
        unknown_field_17: 1.0,
        tiles_x: 1,
        tiles_y: 1,
        animation_type: 0,
        row_index: 0,
        cycles: 1.0,
        unknown_field_18: [0; 8],
    }
}

fn expected_velocity_over_lifetime() -> VelocityOverLifetimeModule {
    VelocityOverLifetimeModule {
        enabled: true,
        x: decoded_minmax(&CurveSpec::curved(3, 30.0, -30.0, Vec::new(), Vec::new())),
        y: decoded_minmax(&CurveSpec::curved(3, 8.0, -8.0, Vec::new(), Vec::new())),
        z: const_curve(0.0, 0.0),
        orbital_x: const_curve(0.0, 0.0),
        orbital_y: const_curve(0.0, 0.0),
        orbital_z: const_curve(0.0, 0.0),
        offset_x: const_curve(0.0, 0.0),
        offset_y: const_curve(0.0, 0.0),
        offset_z: const_curve(0.0, 0.0),
        radial: const_curve(0.0, 0.0),
        speed_modifier: const_curve(0.1, 1.0),
        unknown_module_value_a: false,
    }
}

fn expected_inherit_velocity() -> InheritVelocityModule {
    InheritVelocityModule {
        enabled: false,
        mode: 0,
        multiplier: const_curve(0.0, 0.0),
        unknown_field_19: 0,
        unknown_field_20: const_curve(0.0, 1.0),
        unknown_field_21: [3.0, 2.0],
    }
}

fn expected_force_over_lifetime() -> ForceOverLifetimeModule {
    ForceOverLifetimeModule {
        enabled: false,
        x: const_curve(55.0, 0.0),
        y: const_curve(0.0, 0.0),
        z: const_curve(0.0, 0.0),
        unknown_module_value_a: false,
    }
}

fn expected_external_forces() -> ExternalForcesModule {
    ExternalForcesModule {
        enabled: false,
        multiplier: const_curve(66.0, 1.0),
        unknown_field_22: [0, -1, 0],
    }
}

fn expected_limit_velocity() -> LimitVelocityModule {
    LimitVelocityModule {
        enabled: false,
        x: const_curve(1.0, 1.0),
        y: const_curve(1.0, 1.0),
        z: const_curve(1.0, 1.0),
        magnitude: const_curve(1.0, 1.0),
        unknown_field_23: 1,
        dampen: 0.0,
        drag: const_curve(36.7, 0.0),
    }
}

fn expected_noise() -> NoiseModule {
    NoiseModule {
        enabled: true,
        strength_x: const_curve(0.04, 1.0),
        strength_y: const_curve(1.0, 1.0),
        strength_z: const_curve(1.0, 1.0),
        separate_axes: false,
        frequency: 0.7,
        damping: 0.0,
        octaves: 2,
        octave_multiplier: 0.5,
        octave_scale: 1.0,
        quality: 2,
        scroll_speed: const_curve(-0.04, 0.0),
        unknown_field_24: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, -1.0, 0.0, 2.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 2.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        unknown_field_25: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, -1.0, 0.0, 2.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 2.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        unknown_field_26: decoded_minmax(&CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key([0.0, -1.0, 0.0, 2.0], 0, [0.0, 0.0]),
                key([1.0, 1.0, 2.0, 0.0], 0, [0.0, 0.0]),
            ],
            Vec::new(),
        )),
        unknown_field_27: 0,
        unknown_field_28: const_curve(1.0, 1.0),
        unknown_field_29: const_curve(0.0, 0.0),
        unknown_field_30: const_curve(0.0, 0.0),
        unknown_field_31: 0,
        unknown_field_32: decoded_minmax(&CurveSpec::curved(3, 0.2, 1.0, Vec::new(), Vec::new())),
        unknown_field_33: decoded_minmax(&CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new())),
        unknown_field_34: decoded_minmax(&CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new())),
        unknown_field_35: 0,
        unknown_field_36: 1.0,
        unknown_field_37: 0,
    }
}

fn expected_rotation_by_speed() -> RotationBySpeedModule {
    RotationBySpeedModule {
        enabled: false,
        x: const_curve(0.0, 0.0),
        y: const_curve(0.0, 0.0),
        z: const_curve(std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_4),
        unknown_field_38: [0, 0],
        unknown_field_39: 1.0,
    }
}

fn expected_color_by_speed() -> ColorBySpeedModule {
    ColorBySpeedModule {
        enabled: false,
        color: decoded_minmax_gradient(1, [1.0; 4], [1.0; 4], &white(), &white()),
    }
}

fn expected_collision(spec: &SystemSpec) -> CollisionModule {
    CollisionModule {
        enabled: false,
        unknown_field_40: 1.0,
        unknown_field_41: [0, 0, 0, 65_536],
        unknown_field_42: 0,
        unknown_references_4768: spec.first_refs.clone(),
        unknown_field_43: const_curve(0.0, 0.0),
        unknown_field_44: const_curve(1.0, 1.0),
        unknown_field_45: const_curve(0.0, 0.0),
        unknown_field_46: [0.0, 10_000.0, 1.0],
        unknown_field_47: [-1, 256, 0],
        unknown_field_48: 0.5,
        unknown_field_49: [0; 7],
        unknown_field_50: 1.0,
        unknown_references_5036: spec.second_refs.clone(),
    }
}

fn expected_unknown_module_block_a() -> UnknownModuleBlockA {
    UnknownModuleBlockA {
        unknown_field_51: [0; 5],
        enabled: false,
        unknown_field_52: 0,
        unknown_field_53: 1.0,
        unknown_field_54: 0,
        unknown_field_55: 0.0,
        unknown_field_56: 0,
        unknown_field_57: 0,
        unknown_field_58: 0,
        unknown_field_59: 0x0101_0101,
        unknown_field_60: const_curve(1.0, 1.0),
        unknown_field_61: const_curve(1.0, 1.0),
        unknown_field_62: 20,
    }
}

fn expected_trails() -> TrailsModule {
    TrailsModule {
        enabled: false,
        unknown_field_63: 0,
        unknown_field_64: 1.0,
        unknown_field_65: const_curve(1.0, 1.0),
        unknown_field_66: 0.2,
        unknown_field_67: 0,
        unknown_field_68: [1.0, 1.0],
        unknown_field_69: 1,
        unknown_field_70: 0.5,
        unknown_field_71: 65_792,
        unknown_field_72: 1,
        unknown_field_73: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
        unknown_field_74: const_curve(1.0, 1.0),
        unknown_field_75: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
        unknown_field_76: [0, 0],
        unknown_field_77: 4,
        unknown_field_78: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
        unknown_field_79: const_curve(0.0, 0.0),
        unknown_field_80: const_curve(0.0, 0.0),
        unknown_field_81: const_curve(0.0, 0.0),
        unknown_field_82: const_curve(0.0, 0.0),
        unknown_field_83: 0,
        unknown_field_84: 4,
        unknown_field_85: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
        unknown_field_86: const_curve(0.0, 0.0),
        unknown_field_87: const_curve(0.0, 0.0),
        unknown_field_88: const_curve(0.0, 0.0),
        unknown_field_89: const_curve(0.0, 0.0),
    }
}

pub(super) fn expected_system(spec: &SystemSpec) -> ParticleSystem {
    ParticleSystem {
        game_object: ptr(19086),
        duration: 2.5,
        simulation_speed: 0.75,
        unknown_general_value_a: 0,
        unknown_general_value_b: 0,
        unknown_general_value_c: 0,
        unknown_general_value_d: 0.0,
        unknown_field_1: 1.0,
        unknown_general_value_e: 0,
        loop_flag: true,
        prewarm: true,
        play_on_awake: true,
        unknown_general_value_f: false,
        unknown_general_value_g: 1,
        start_delay: const_curve(0.0, 0.0),
        simulation_space: 1,
        custom_space_reference: ptr(0),
        scaling_mode: 0,
        unknown_field_2: 0,
        initial: expected_initial(),
        shape: expected_shape(),
        emission: expected_emission(spec),
        size_over_lifetime: expected_size_over_lifetime(),
        rotation_over_lifetime: expected_rotation_over_lifetime(),
        color_over_lifetime: expected_color_over_lifetime(),
        texture_sheet: expected_texture_sheet(),
        velocity_over_lifetime: expected_velocity_over_lifetime(),
        inherit_velocity: expected_inherit_velocity(),
        force_over_lifetime: expected_force_over_lifetime(),
        external_forces: expected_external_forces(),
        limit_velocity: expected_limit_velocity(),
        noise: expected_noise(),
        rotation_by_speed: expected_rotation_by_speed(),
        color_by_speed: expected_color_by_speed(),
        collision: expected_collision(spec),
        unknown_module_block_a: expected_unknown_module_block_a(),
        trails: expected_trails(),
    }
}
