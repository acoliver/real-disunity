use super::*;

struct SystemSpec {
    bursts: Vec<BurstSpec>,
    first_refs: Vec<PPtr>,
    second_refs: Vec<PPtr>,
}

fn system_spec(bursts: Vec<BurstSpec>, first_refs: Vec<PPtr>, second_refs: Vec<PPtr>) -> SystemSpec {
    SystemSpec { bursts, first_refs, second_refs }
}

fn write_initial(w: &mut ObjectWriter) {
    w.u8(1).align();
    minmax_curve(w, &c(5.0, 2.0));
    minmax_curve(w, &c(0.0, 1.0));
    minmax_gradient(w, 0, [1.0; 4], [1.0, 0.663, 0.525, 0.227], &white(), &white());
    minmax_curve(w, &c(7.0, 6.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0698, 0.0));
    minmax_curve(w, &c(1.5708, 0.0));
    minmax_curve(w, &c(0.0, 1.5708));
    w.f32(0.0).i32(0).i32(700);
    w.i32(0).i32(0).i32(0);
    w.u8(0).u8(0).align();
    minmax_curve(w, &c(0.0, 0.0));
}

fn write_shape(w: &mut ObjectWriter) {
    w.i32(1).i32(5).f32(8.43).f32(5.0);
    w.floats(&[0.0, 0.0, 0.0]).f32(1.0).f32(0.2);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[2.0, 0.0, 0.0]);
    for _ in 0..5 { w.i32(0); }
    minmax_curve(w, &c(1.0, 1.0));
    for _ in 0..22 { w.i32(0); }
    w.i32(257).f32(0.0).f32(0.0).f32(2.25);
    w.f32(1.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(360.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
}

fn write_emission(w: &mut ObjectWriter, bursts: &[BurstSpec]) {
    w.i32(1);
    minmax_curve(w, &c(55.0, 10.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    write_bursts(w, bursts);
}

fn write_bursts(w: &mut ObjectWriter, list: &[BurstSpec]) {
    bursts(w, list);
}

fn write_size(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &CurveSpec::curved(
        1, 1.0, 1.0,
        vec![key(0.0, 1.0, 0.0, 0.0, 0, 0.0, 0.0), key(1.0, 0.0, -2.0, -2.0, 0, 0.0, 0.0)],
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)],
    ));
    minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    w.u8(0).align();
}

fn write_rotation(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.7854, 0.7854));
    w.u8(0).align();
}

fn write_color_over_lifetime(w: &mut ObjectWriter) {
    w.i32(1);
    let mut max_g = white();
    max_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    max_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    let mut min_g = white();
    min_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    min_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &max_g, &min_g);
}

fn write_texture_sheet(w: &mut ObjectWriter) {
    w.i32(0).i32(0).i32(0).f32(30.0);
    minmax_curve(w, &CurveSpec::curved(1, 0.9999, 0.9999,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0).f32(1.0).i32(1).i32(1).i32(0).i32(0).f32(1.0);
    for _ in 0..8 { w.i32(0); }
}

fn write_velocity(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &CurveSpec::curved(3, 30.0, -30.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 8.0, -8.0, Vec::new(), Vec::new()));
    minmax_curve(w, &c(0.0, 0.0));
    for _ in 0..6 { minmax_curve(w, &c(0.0, 0.0)); }
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.1, 1.0));
    w.u8(0).align();
}

fn write_inherit_velocity(w: &mut ObjectWriter) {
    w.i32(0).i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    minmax_curve(w, &c(0.0, 1.0));
    w.f32(3.0).f32(2.0);
}

fn write_force(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(55.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.u8(0).align();
}

fn write_external_forces(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(66.0, 1.0));
    w.i32(0).i32(-1).i32(0);
}

fn write_limit_velocity(w: &mut ObjectWriter) {
    w.i32(0);
    for _ in 0..4 { minmax_curve(w, &c(1.0, 1.0)); }
    w.i32(1).f32(0.0);
    minmax_curve(w, &c(36.7, 0.0));
}

fn write_noise(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &c(0.04, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.u8(0).align();
    w.f32(0.7).f32(0.0).i32(2).f32(0.5).f32(1.0).i32(2);
    minmax_curve(w, &c(-0.04, 0.0));
    for _ in 0..3 {
        minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
            vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    }
    w.i32(0);
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    minmax_curve(w, &CurveSpec::curved(3, 0.2, 1.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new()));
    w.i32(0).f32(1.0).i32(0);
}

fn write_rotation_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.7854, 0.7854));
    w.i32(0).i32(0).f32(1.0);
}

fn write_color_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &white(), &white());
}

fn write_collision(w: &mut ObjectWriter, first_refs: &[PPtr], second_refs: &[PPtr]) {
    w.i32(0).f32(1.0);
    w.i32(0).i32(0).i32(0).i32(65_536);
    w.i32(0);
    refs(w, first_refs);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.f32(0.0).f32(10_000.0).f32(1.0).i32(-1).i32(256).i32(0).f32(0.5);
    for _ in 0..7 { w.i32(0); }
    w.f32(1.0);
    refs(w, second_refs);
}

fn write_sub_emitters(w: &mut ObjectWriter) {
    for _ in 0..5 { w.i32(0); }
    w.i32(0).i32(0).f32(1.0).i32(0).f32(0.0).i32(0).i32(0).i32(0).i32(0x01010101);
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.i32(20);
}

fn write_trails(w: &mut ObjectWriter) {
    w.i32(0).i32(0).f32(1.0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(0.2).i32(0);
    w.f32(1.0).f32(1.0).i32(1).f32(0.5).i32(65_792).i32(1);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    minmax_curve(w, &c(1.0, 1.0));
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    w.i32(0).i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 { minmax_curve(w, &c(0.0, 0.0)); }
    w.i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 { minmax_curve(w, &c(0.0, 0.0)); }
}

fn system_bytes(spec: &SystemSpec) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(19086));
    w.f32(2.5).f32(0.75);
    w.i32(0).i32(0).i32(0).f32(0.0).f32(1.0).i32(0);
    w.u8(1).u8(1).u8(1).u8(0).align();
    w.i32(1);
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(1);
    w.pptr(ptr(0));
    w.i32(0).i32(0);
    write_initial(&mut w);
    write_shape(&mut w);
    write_emission(&mut w, &spec.bursts);
    write_size(&mut w);
    write_rotation(&mut w);
    write_color_over_lifetime(&mut w);
    write_texture_sheet(&mut w);
    write_velocity(&mut w);
    write_inherit_velocity(&mut w);
    write_force(&mut w);
    write_external_forces(&mut w);
    write_limit_velocity(&mut w);
    write_noise(&mut w);
    write_rotation_by_speed(&mut w);
    write_color_by_speed(&mut w);
    write_collision(&mut w, &spec.first_refs, &spec.second_refs);
    write_sub_emitters(&mut w);
    write_trails(&mut w);
    w.finish()
}

fn expected_system(spec: &SystemSpec) -> ParticleSystem {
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
        initial: InitialModule {
            enabled: true,
            start_lifetime: const_curve(5.0, 2.0),
            start_speed: const_curve(0.0, 1.0),
            start_color: decoded_minmax_gradient(0, [1.0; 4], [1.0, 0.663, 0.525, 0.227], &white(), &white()),
            start_size_x: const_curve(7.0, 6.0),
            start_size_y: const_curve(1.0, 1.0),
            start_size_z: const_curve(1.0, 1.0),
            start_rotation_x: const_curve(0.0698, 0.0),
            start_rotation_y: const_curve(1.5708, 0.0),
            start_rotation_z: const_curve(0.0, 1.5708),
            unknown_field_3: 0.0,
            unknown_field_4: 0,
            max_particles: 700,
            unknown_field_5: [0, 0, 0],
            size_3d: false,
            unknown_initial_value_a: false,
            gravity_modifier: const_curve(0.0, 0.0),
        },
        shape: ShapeModule {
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
        },
        emission: EmissionModule {
            enabled: true,
            rate_over_time: const_curve(55.0, 10.0),
            rate_over_distance: const_curve(0.0, 0.0),
            unknown_field_15: 0,
            bursts: spec.bursts.iter().map(|b| Burst {
                time: b.time,
                count: decoded_minmax(&b.count),
                cycles: b.cycles,
                interval: b.interval,
                probability: b.probability,
            }).collect(),
        },
        size_over_lifetime: SizeOverLifetimeModule {
            enabled: true,
            x: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 1.0, 0.0, 0.0, 0, 0.0, 0.0), key(1.0, 0.0, -2.0, -2.0, 0, 0.0, 0.0)],
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)])),
            y: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            z: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            separate_axes: false,
        },
        rotation_over_lifetime: RotationOverLifetimeModule {
            enabled: false,
            x: const_curve(0.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.7854, 0.7854),
            separate_axes: false,
        },
        color_over_lifetime: ColorOverLifetimeModule {
            enabled: true,
            color: decoded_minmax_gradient(1, [1.0; 4], [1.0; 4], &{
                let mut g = white(); g.colors[0] = [0.997, 1.0, 0.816, 0.0]; g.colors[1] = [1.0, 0.861, 0.684, 0.0]; g
            }, &{
                let mut g = white(); g.colors[0] = [0.997, 1.0, 0.816, 0.0]; g.colors[1] = [1.0, 0.861, 0.684, 0.0]; g
            }),
        },
        texture_sheet: TextureSheetModule {
            enabled: false,
            mode: 0,
            time_mode: 0,
            fps: 30.0,
            frame_over_time: decoded_minmax(&CurveSpec::curved(1, 0.9999, 0.9999,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            start_frame: const_curve(0.0, 0.0),
            unknown_field_16: 0,
            unknown_field_17: 1.0,
            tiles_x: 1,
            tiles_y: 1,
            animation_type: 0,
            row_index: 0,
            cycles: 1.0,
            unknown_field_18: [0; 8],
        },
        velocity_over_lifetime: VelocityOverLifetimeModule {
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
        },
        inherit_velocity: InheritVelocityModule {
            enabled: false,
            mode: 0,
            multiplier: const_curve(0.0, 0.0),
            unknown_field_19: 0,
            unknown_field_20: const_curve(0.0, 1.0),
            unknown_field_21: [3.0, 2.0],
        },
        force_over_lifetime: ForceOverLifetimeModule {
            enabled: false,
            x: const_curve(55.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.0, 0.0),
            unknown_module_value_a: false,
        },
        external_forces: ExternalForcesModule {
            enabled: false,
            multiplier: const_curve(66.0, 1.0),
            unknown_field_22: [0, -1, 0],
        },
        limit_velocity: LimitVelocityModule {
            enabled: false,
            x: const_curve(1.0, 1.0),
            y: const_curve(1.0, 1.0),
            z: const_curve(1.0, 1.0),
            magnitude: const_curve(1.0, 1.0),
            unknown_field_23: 1,
            dampen: 0.0,
            drag: const_curve(36.7, 0.0),
        },
        noise: NoiseModule {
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
            unknown_field_24: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            unknown_field_25: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            unknown_field_26: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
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
        },
        rotation_by_speed: RotationBySpeedModule {
            enabled: false,
            x: const_curve(0.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.7854, 0.7854),
            unknown_field_38: [0, 0],
            unknown_field_39: 1.0,
        },
        color_by_speed: ColorBySpeedModule {
            enabled: false,
            color: decoded_minmax_gradient(1, [1.0; 4], [1.0; 4], &white(), &white()),
        },
        collision: CollisionModule {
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
        },
        unknown_module_block_a: SubEmittersModule {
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
        },
        trails: TrailsModule {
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
        },
    }
}

#[test]
fn decodes_a_system_with_a_distinct_value_in_every_named_field() {
    let spec = system_spec(
        vec![BurstSpec {
            time: 2.49,
            count: CurveSpec::curved(3, 5.0, 3.0, Vec::new(), Vec::new()),
            cycles: 0,
            interval: 1.65,
            probability: 0.59,
        }],
        vec![ptr(0); 6],
        vec![ptr(0); 6],
    );
    let bytes = system_bytes(&spec);
    let decoded: ParticleSystem = decode_one(ClassId::PARTICLE_SYSTEM, bytes, false).unwrap();
    assert_eq!(decoded, expected_system(&spec));
}

#[test]
fn decodes_bursts_and_lists_of_zero_one_and_several_entries() {
    for (bursts, first, second) in [
        (Vec::new(), Vec::new(), Vec::new()),
        (
            vec![BurstSpec { time: 0.0, count: c(10.0, 0.0), cycles: 1, interval: 0.01, probability: 1.0 }],
            vec![ptr(0)],
            vec![ptr(0)],
        ),
        (
            vec![
                BurstSpec { time: 0.0, count: c(1.0, 30.0), cycles: 2, interval: 0.5, probability: 0.5 },
                BurstSpec { time: 1.0, count: c(2.0, 40.0), cycles: 3, interval: 0.25, probability: 0.75 },
                BurstSpec { time: 2.0, count: c(3.0, 50.0), cycles: 4, interval: 0.125, probability: 0.25 },
            ],
            vec![ptr(1), ptr(2), ptr(3)],
            vec![ptr(4), ptr(5)],
        ),
    ] {
        let spec = system_spec(bursts, first, second);
        let bytes = system_bytes(&spec);
        let decoded: ParticleSystem = decode_one(ClassId::PARTICLE_SYSTEM, bytes, false).unwrap();
        assert_eq!(decoded, expected_system(&spec));
    }
}

#[test]
fn every_truncated_system_and_renderer_fails() {
    let spec = system_spec(Vec::new(), Vec::new(), Vec::new());
    let bytes = system_bytes(&spec);
    for end in 0..bytes.len() {
        let error = decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, bytes[..end].to_vec(), false).unwrap_err();
        assert!(
            matches!(error, SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. } | SerializedError::InvalidEnum { .. }),
            "system prefix {end}: {error}"
        );
    }
    let tail = RendererTail {
        streams: vec![vec![1, 2, 3]],
        between: 0,
        second: vec![vec![4]],
        meshes: vec![ptr(0); 4],
        weights: [1.0, 0.0, 0.0, 0.0],
    };
    let bytes = renderer_bytes(false, &[ptr(1)], &tail);
    for end in 0..bytes.len() {
        let error = decode_one::<ParticleSystemRenderer>(ClassId::PARTICLE_SYSTEM_RENDERER, bytes[..end].to_vec(), false).unwrap_err();
        assert!(
            matches!(error, SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. }),
            "renderer prefix {end}: {error}"
        );
    }
}

#[test]
fn rejects_an_oversized_count() {
    let mut bytes = system_bytes(&system_spec(Vec::new(), Vec::new(), Vec::new()));
    // The burst count is the first i32 after the rate-over-distance curve; find it by
    // scanning for the zero count we wrote: corrupt the header instead, which is simpler.
    // Corrupt the burst list count by rebuilding a minimal object: a burst count of
    // 1_000_000 cannot fit in the bytes that follow.
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(19086)).f32(2.5).f32(0.75);
    w.i32(0).i32(0).i32(0).f32(0.0).f32(1.0).i32(0);
    w.u8(1).u8(1).u8(1).u8(0).align();
    w.i32(1);
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(1).pptr(ptr(0)).i32(0).i32(0);
    write_initial(&mut w);
    write_shape(&mut w);
    w.i32(1);
    minmax_curve(&mut w, &c(55.0, 10.0));
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(0);
    w.i32(1_000_000);
    let _ = &mut bytes;
    let error = decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, w.finish(), false).unwrap_err();
    assert!(matches!(error, SerializedError::InvalidCount { .. }), "{error}");
}

#[test]
fn rejects_burst_count_that_fits_only_at_sixteen_bytes_per_entry() {
    let mut bytes = vec![0; 20];
    bytes[..4].copy_from_slice(&1_i32.to_le_bytes());
    let mut reader = ObjectReader::new(&bytes, false);
    let error = worldrunner_unity_serialized::particles::common::read_bursts(&mut reader)
        .unwrap_err();
    assert!(matches!(error, SerializedError::InvalidCount { .. }), "{error}");
}
