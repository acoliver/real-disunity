use super::*;

fn light_fit() -> Mat4 {
    glam::camera::rh::proj::directx::orthographic(-8.0, 8.0, -6.0, 6.0, 0.1, 80.0)
        * glam::camera::rh::view::look_at_mat4(Vec3::new(3.0, 4.0, 5.0), Vec3::ZERO, Vec3::Z)
}

fn input(frame: u64) -> CascadeRefreshInput {
    CascadeRefreshInput {
        frame,
        matrix: light_fit(),
        toward_light: Vec3::Z,
        resolution: 1024,
        generation: 0,
        capture: false,
    }
}

fn staggered() -> CascadeRefreshPolicy {
    CascadeRefreshPolicy {
        intervals: [1, 2, 4, 4],
        phases: [0, 0, 1, 3],
        max_non_near: 1,
        light_delta_radians: 0.01,
    }
}

#[test]
fn default_refreshes_every_cascade_every_frame() {
    let policy = CascadeRefreshPolicy::default();
    let mut states = [CascadeRefreshState::default(); 4];
    for frame in 0..12 {
        for (index, state) in states.iter_mut().enumerate() {
            let request = input(frame);
            let reason = policy.reason(index, state, request).unwrap();
            state.record(request, reason);
            assert_eq!(state.last_frame(), Some(frame));
            assert_eq!(state.matrix(), Some(request.matrix));
        }
    }
}

#[test]
fn identical_non_identity_fit_does_not_force_refresh() {
    let policy = staggered();
    let mut state = CascadeRefreshState::default();
    state.record(input(0), RefreshReason::Uninitialized);
    assert_eq!(policy.reason(2, &state, input(2)), None);
}

#[test]
fn moving_camera_refreshes_near_every_frame_and_far_only_in_staggered_slots() {
    let policy = staggered();
    assert!(policy.validate().is_ok());
    let mut states = [CascadeRefreshState::default(); 4];
    for state in &mut states {
        state.record(input(0), RefreshReason::Uninitialized);
    }
    let mut far_slots = [0_u64; 3];
    for frame in 1..33 {
        let mut far_count = 0;
        for (index, state) in states.iter_mut().enumerate() {
            let mut request = input(frame);
            request.matrix.w_axis.x +=
                f32::from(u16::try_from(frame).expect("bounded test frame")) / 1024.0;
            let reason = policy.reason(index, state, request);
            let scheduled = index == 0
                || frame % u64::from(policy.intervals[index]) == u64::from(policy.phases[index]);
            assert_eq!(reason, scheduled.then_some(RefreshReason::Interval));
            if let Some(reason) = reason {
                far_count += usize::from(index > 0);
                state.record(request, reason);
                if index > 0 {
                    far_slots[index - 1] += 1;
                }
            }
        }
        assert!(far_count <= 1);
        assert_eq!(states[0].last_frame(), Some(frame));
    }
    assert_eq!(far_slots, [16, 8, 8]);
}

#[test]
fn still_camera_does_not_refresh_far_cascades_outside_slots() {
    let policy = staggered();
    let mut states = [CascadeRefreshState::default(); 4];
    for state in &mut states {
        state.record(input(0), RefreshReason::Uninitialized);
    }
    for frame in 1..33 {
        for (index, state) in states.iter_mut().enumerate().skip(1) {
            let expected = (frame % u64::from(policy.intervals[index])
                == u64::from(policy.phases[index]))
            .then_some(RefreshReason::Interval);
            let request = input(frame);
            assert_eq!(policy.reason(index, state, request), expected);
            if let Some(reason) = expected {
                state.record(request, reason);
            }
        }
    }
}

#[test]
fn forced_triggers_refresh_immediately_and_keep_rendered_matrix_until_recorded() {
    let policy = staggered();
    let mut state = CascadeRefreshState::default();
    state.record(input(0), RefreshReason::Uninitialized);
    assert_eq!(policy.reason(2, &state, input(2)), None);
    let mut cases = Vec::new();
    let mut changed = input(2);
    changed.toward_light = Vec3::new(0.1, 0.0, 1.0).normalize();
    cases.push((changed, RefreshReason::Light));
    changed = input(2);
    changed.matrix.z_axis.z = 0.5;
    cases.push((changed, RefreshReason::DepthRange));
    changed = input(2);
    changed.generation = 1;
    cases.push((changed, RefreshReason::Generation));
    changed = input(2);
    changed.resolution = 512;
    cases.push((changed, RefreshReason::Resolution));
    changed = input(2);
    changed.capture = true;
    cases.push((changed, RefreshReason::Capture));
    for (request, expected) in cases {
        assert_eq!(policy.reason(2, &state, request), Some(expected));
        assert_eq!(state.matrix(), Some(light_fit()));
    }
    state.invalidate();
    assert_eq!(
        policy.reason(2, &state, input(2)),
        Some(RefreshReason::Invalidated)
    );
}

#[test]
fn invalid_policies_reject_overlapping_periodic_slots() {
    let mut policy = staggered();
    policy.phases[3] = 1;
    assert!(policy.validate().is_err());
    policy = staggered();
    policy.intervals[1] = 0;
    assert!(policy.validate().is_err());
    policy = staggered();
    policy.light_delta_radians = f32::NAN;
    assert!(policy.validate().is_err());
}

#[test]
fn zero_light_threshold_refreshes_on_any_change_and_never_on_an_unchanged_sun() {
    let policy = CascadeRefreshPolicy {
        light_delta_radians: 0.0,
        ..staggered()
    };
    let suns = [
        Vec3::new(0.900_200_84, 0.207_827_96, 0.382_682_92),
        Vec3::new(0.3, -0.4, 0.866_025_4).normalize(),
        Vec3::new(-0.577_350_26, 0.577_350_26, 0.577_350_26),
    ];
    for sun in suns {
        let mut rendered = input(0);
        rendered.toward_light = sun;
        let mut state = CascadeRefreshState::default();
        state.record(rendered, RefreshReason::Uninitialized);
        let mut next = input(2);
        next.toward_light = sun;
        assert_eq!(policy.reason(2, &state, next), None, "{sun:?}");
        next.toward_light = Vec3::new(sun.x + 1.0e-6, sun.y, sun.z);
        assert_eq!(
            policy.reason(2, &state, next),
            Some(RefreshReason::Light),
            "{sun:?}"
        );
    }
}
