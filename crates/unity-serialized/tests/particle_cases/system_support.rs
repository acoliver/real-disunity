use super::*;

pub(super) struct SystemSpec {
    pub(super) bursts: Vec<BurstSpec>,
    pub(super) first_refs: Vec<PPtr>,
    pub(super) second_refs: Vec<PPtr>,
}

pub(super) fn system_spec(
    bursts: Vec<BurstSpec>,
    first_refs: Vec<PPtr>,
    second_refs: Vec<PPtr>,
) -> SystemSpec {
    SystemSpec {
        bursts,
        first_refs,
        second_refs,
    }
}

pub(super) fn write_initial(w: &mut ObjectWriter) {
    w.u8(1).align();
    minmax_curve(w, &c(5.0, 2.0));
    minmax_curve(w, &c(0.0, 1.0));
    minmax_gradient(
        w,
        0,
        [1.0; 4],
        [1.0, 0.663, 0.525, 0.227],
        &white(),
        &white(),
    );
    minmax_curve(w, &c(7.0, 6.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0698, 0.0));
    minmax_curve(w, &c(std::f32::consts::FRAC_PI_2, 0.0));
    minmax_curve(w, &c(0.0, std::f32::consts::FRAC_PI_2));
    w.f32(0.0).i32(0).i32(700);
    w.i32(0).i32(0).i32(0);
    w.u8(0).u8(0).align();
    minmax_curve(w, &c(0.0, 0.0));
}

pub(super) fn write_shape(w: &mut ObjectWriter) {
    w.i32(1).i32(5).f32(8.43).f32(5.0);
    w.floats(&[0.0, 0.0, 0.0]).f32(1.0).f32(0.2);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[2.0, 0.0, 0.0]);
    for _ in 0..5 {
        w.i32(0);
    }
    minmax_curve(w, &c(1.0, 1.0));
    for _ in 0..22 {
        w.i32(0);
    }
    w.i32(257).f32(0.0).f32(0.0).f32(2.25);
    w.f32(1.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(360.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
}

pub(super) fn write_emission(w: &mut ObjectWriter, bursts: &[BurstSpec]) {
    w.i32(1);
    minmax_curve(w, &c(55.0, 10.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    write_bursts(w, bursts);
}

pub(super) fn write_bursts(w: &mut ObjectWriter, list: &[BurstSpec]) {
    bursts(w, list);
}

pub(super) fn write_size(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(
        w,
        &CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key(0.0, 1.0, 0.0, 0.0, 0, 0.0, 0.0),
                key(1.0, 0.0, -2.0, -2.0, 0, 0.0, 0.0),
            ],
            vec![
                key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0),
                key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0),
            ],
        ),
    );
    minmax_curve(
        w,
        &CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0),
                key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0),
            ],
            Vec::new(),
        ),
    );
    minmax_curve(
        w,
        &CurveSpec::curved(
            1,
            1.0,
            1.0,
            vec![
                key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0),
                key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0),
            ],
            Vec::new(),
        ),
    );
    w.u8(0).align();
}

pub(super) fn write_rotation(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(
        w,
        &c(std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_4),
    );
    w.u8(0).align();
}

pub(super) fn write_color_over_lifetime(w: &mut ObjectWriter) {
    w.i32(1);
    let mut max_g = white();
    max_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    max_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    let mut min_g = white();
    min_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    min_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &max_g, &min_g);
}

pub(super) fn write_texture_sheet(w: &mut ObjectWriter) {
    w.i32(0).i32(0).i32(0).f32(30.0);
    minmax_curve(
        w,
        &CurveSpec::curved(
            1,
            0.9999,
            0.9999,
            vec![
                key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0),
                key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0),
            ],
            Vec::new(),
        ),
    );
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0).f32(1.0).i32(1).i32(1).i32(0).i32(0).f32(1.0);
    for _ in 0..8 {
        w.i32(0);
    }
}

pub(super) fn write_velocity(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(
        w,
        &CurveSpec::curved(3, 30.0, -30.0, Vec::new(), Vec::new()),
    );
    minmax_curve(w, &CurveSpec::curved(3, 8.0, -8.0, Vec::new(), Vec::new()));
    minmax_curve(w, &c(0.0, 0.0));
    for _ in 0..6 {
        minmax_curve(w, &c(0.0, 0.0));
    }
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.1, 1.0));
    w.u8(0).align();
}

pub(super) fn write_inherit_velocity(w: &mut ObjectWriter) {
    w.i32(0).i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    minmax_curve(w, &c(0.0, 1.0));
    w.f32(3.0).f32(2.0);
}

pub(super) fn write_force(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(55.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.u8(0).align();
}

pub(super) fn write_external_forces(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(66.0, 1.0));
    w.i32(0).i32(-1).i32(0);
}

pub(super) fn write_limit_velocity(w: &mut ObjectWriter) {
    w.i32(0);
    for _ in 0..4 {
        minmax_curve(w, &c(1.0, 1.0));
    }
    w.i32(1).f32(0.0);
    minmax_curve(w, &c(36.7, 0.0));
}

pub(super) fn write_noise(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &c(0.04, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.u8(0).align();
    w.f32(0.7).f32(0.0).i32(2).f32(0.5).f32(1.0).i32(2);
    minmax_curve(w, &c(-0.04, 0.0));
    for _ in 0..3 {
        minmax_curve(
            w,
            &CurveSpec::curved(
                1,
                1.0,
                1.0,
                vec![
                    key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0),
                    key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0),
                ],
                Vec::new(),
            ),
        );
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

pub(super) fn write_rotation_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(
        w,
        &c(std::f32::consts::FRAC_PI_4, std::f32::consts::FRAC_PI_4),
    );
    w.i32(0).i32(0).f32(1.0);
}

pub(super) fn write_color_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &white(), &white());
}

pub(super) fn write_collision(w: &mut ObjectWriter, first_refs: &[PPtr], second_refs: &[PPtr]) {
    w.i32(0).f32(1.0);
    w.i32(0).i32(0).i32(0).i32(65_536);
    w.i32(0);
    refs(w, first_refs);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.f32(0.0)
        .f32(10_000.0)
        .f32(1.0)
        .i32(-1)
        .i32(256)
        .i32(0)
        .f32(0.5);
    for _ in 0..7 {
        w.i32(0);
    }
    w.f32(1.0);
    refs(w, second_refs);
}

pub(super) fn write_unknown_module_block_a(w: &mut ObjectWriter) {
    for _ in 0..5 {
        w.i32(0);
    }
    w.i32(0)
        .i32(0)
        .f32(1.0)
        .i32(0)
        .f32(0.0)
        .i32(0)
        .i32(0)
        .i32(0)
        .i32(0x0101_0101);
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.i32(20);
}

pub(super) fn write_trails(w: &mut ObjectWriter) {
    w.i32(0).i32(0).f32(1.0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(0.2).i32(0);
    w.f32(1.0).f32(1.0).i32(1).f32(0.5).i32(65_792).i32(1);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    minmax_curve(w, &c(1.0, 1.0));
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    w.i32(0).i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 {
        minmax_curve(w, &c(0.0, 0.0));
    }
    w.i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 {
        minmax_curve(w, &c(0.0, 0.0));
    }
}

pub(super) fn system_bytes(spec: &SystemSpec) -> Vec<u8> {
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
    write_unknown_module_block_a(&mut w);
    write_trails(&mut w);
    w.finish()
}
