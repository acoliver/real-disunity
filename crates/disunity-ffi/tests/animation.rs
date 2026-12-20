//! The animation ABI: clips and controllers register, an animator's controller,
//! state, speed and pause reach the world, and invalid handles and curves are rejected.

use worldrunner_disunity_ffi::{abi::*, animation::*, camera_layers::disunity_camera_layer_create};

const ANIMATOR: u32 = 95;

struct Fixture {
    world: u64,
    animator: u64,
}

impl Fixture {
    fn new() -> Self {
        let (mut world, mut object, mut animator) = (0, 0, 0);
        unsafe {
            assert_eq!(disunity_world_create(&mut world).code, 0);
            assert_eq!(disunity_gameobject_create(world, &mut object).code, 0);
            assert_eq!(
                disunity_camera_layer_create(world, object, ANIMATOR, &mut animator).code,
                0
            );
        }
        Self { world, animator }
    }

    fn text(&self, bytes: &[u8]) -> Vec<u8> {
        let mut text = bytes.to_vec();
        text.push(0);
        text
    }

    fn key(time: f32, value: f32) -> DisunityKey {
        DisunityKey {
            time,
            value,
            in_slope: 1.0,
            out_slope: 1.0,
            in_weight: 0.0,
            out_weight: 0.0,
            weighted_mode: 0,
        }
    }

    fn slide_clip(&self) -> u64 {
        let name = self.text(b"Slide");
        let path = self.text(b"Child");
        let keys = [Self::key(0.0, 0.0), Self::key(1.0, 1.0)];
        let x = DisunityCurve {
            channel: 0,
            count: 2,
            keys: keys.as_ptr() as u64,
        };
        let y = DisunityCurve {
            channel: 1,
            count: 2,
            keys: keys.as_ptr() as u64,
        };
        let z = DisunityCurve {
            channel: 2,
            count: 2,
            keys: keys.as_ptr() as u64,
        };
        let components = [x, y, z];
        let curve = DisunityTransformCurve {
            path: path.as_ptr() as u64,
            target: 0,
            curve_count: 3,
            curves: components.as_ptr() as u64,
        };
        let mut handle = 0;
        let result = unsafe {
            disunity_animation_clip_register(
                self.world,
                name.as_ptr() as u64,
                1.0,
                60.0,
                0,
                &curve,
                1,
                &mut handle,
            )
        };
        assert_eq!(result.code, 0, "the clip registers");
        handle
    }

    fn controller(&self, clip: u64) -> u64 {
        let name = self.text(b"Main");
        let states = [
            DisunityControllerState {
                short_name_hash: 11,
                full_path_hash: 111,
                clip,
                speed: 1.0,
            },
            DisunityControllerState {
                short_name_hash: 22,
                full_path_hash: 222,
                clip: 0,
                speed: 2.0,
            },
        ];
        let mut handle = 0;
        let result = unsafe {
            disunity_animation_controller_register(
                self.world,
                name.as_ptr() as u64,
                states.as_ptr(),
                2,
                0,
                &mut handle,
            )
        };
        assert_eq!(result.code, 0, "the controller registers");
        handle
    }

    fn state(&self) -> DisunityAnimatorState {
        let mut state = DisunityAnimatorState::default();
        assert_eq!(
            unsafe { disunity_animator_state_read(self.world, self.animator, &mut state) }.code,
            0
        );
        state
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(unsafe { disunity_world_destroy(self.world) }.code, 0);
    }
}

#[test]
fn a_clip_and_controller_register_and_an_animator_enters_the_default_state() {
    let fixture = Fixture::new();
    assert_eq!(fixture.state().present, 0, "no controller yet");
    let clip = fixture.slide_clip();
    let controller = fixture.controller(clip);
    assert_eq!(
        disunity_animator_controller_write(fixture.world, fixture.animator, controller).code,
        0
    );
    let state = fixture.state();
    assert_eq!(state.present, 1);
    assert_eq!(state.short_name_hash, 11);
    assert_eq!(state.clip, clip);
    assert_eq!(state.length, 1.0);
    assert_eq!(state.normalized_time, 0.0);
    assert_eq!(state.speed, 1.0);
}

#[test]
fn play_enters_a_state_by_either_hash_at_a_normalized_time() {
    let fixture = Fixture::new();
    let controller = fixture.controller(fixture.slide_clip());
    disunity_animator_controller_write(fixture.world, fixture.animator, controller);
    assert_eq!(
        disunity_animator_play(fixture.world, fixture.animator, 222, 0.25).code,
        0
    );
    let state = fixture.state();
    assert_eq!(state.short_name_hash, 22);
    assert_eq!(state.clip, 0, "the second state plays no clip");
    assert_eq!(state.speed, 2.0);
    assert_eq!(
        disunity_animator_play(fixture.world, fixture.animator, 111, 0.5).code,
        0
    );
    let state = fixture.state();
    assert_eq!(state.short_name_hash, 11);
    assert_eq!(state.normalized_time, 0.5);
    assert_eq!(state.time, 0.5);
}

#[test]
fn speed_pause_and_resume_round_trip() {
    let fixture = Fixture::new();
    let mut speed = 0.0;
    assert_eq!(
        unsafe { disunity_animator_speed_read(fixture.world, fixture.animator, &mut speed) }.code,
        0
    );
    assert_eq!(speed, 1.0);
    assert_eq!(
        disunity_animator_speed_write(fixture.world, fixture.animator, 2.5).code,
        0
    );
    assert_eq!(
        unsafe { disunity_animator_speed_read(fixture.world, fixture.animator, &mut speed) }.code,
        0
    );
    assert_eq!(speed, 2.5);
    assert_eq!(
        disunity_animator_pause(fixture.world, fixture.animator).code,
        0
    );
    assert_eq!(
        disunity_animator_resume(fixture.world, fixture.animator).code,
        0
    );
    assert_ne!(
        disunity_animator_speed_write(fixture.world, fixture.animator, f32::NAN).code,
        0,
        "a non-finite speed is rejected"
    );
}

#[test]
fn clearing_the_controller_leaves_no_state() {
    let fixture = Fixture::new();
    let controller = fixture.controller(fixture.slide_clip());
    disunity_animator_controller_write(fixture.world, fixture.animator, controller);
    assert_eq!(fixture.state().present, 1);
    assert_eq!(
        disunity_animator_controller_write(fixture.world, fixture.animator, 0).code,
        0
    );
    assert_eq!(fixture.state().present, 0);
}

#[test]
fn invalid_handles_and_unknown_states_are_rejected() {
    let fixture = Fixture::new();
    assert_ne!(
        disunity_animator_controller_write(fixture.world, 999_999, 0).code,
        0,
        "an unknown component handle"
    );
    assert_ne!(
        disunity_animator_controller_write(fixture.world, fixture.animator, 999_999).code,
        0,
        "an unknown controller handle"
    );
    assert_ne!(
        disunity_animator_play(fixture.world, fixture.animator, 11, 0.0).code,
        0,
        "play with no controller"
    );
    let controller = fixture.controller(fixture.slide_clip());
    disunity_animator_controller_write(fixture.world, fixture.animator, controller);
    assert_ne!(
        disunity_animator_play(fixture.world, fixture.animator, 999, 0.0).code,
        0,
        "an unknown state hash"
    );
    assert_ne!(
        disunity_animator_play(fixture.world, fixture.animator, 11, f32::NAN).code,
        0,
        "a non-finite normalized time"
    );
}

#[test]
fn sparse_transform_channels_register_with_nonzero_handles_and_bad_wraps_are_rejected() {
    let fixture = Fixture::new();
    let name = fixture.text(b"Broken");
    let path = fixture.text(b"Child");
    let keys = [Fixture::key(0.0, 0.0), Fixture::key(1.0, 1.0)];
    let x = DisunityCurve {
        channel: 0,
        count: 2,
        keys: keys.as_ptr() as u64,
    };
    let components = [x];
    let curve = DisunityTransformCurve {
        path: path.as_ptr() as u64,
        target: 0,
        curve_count: 1,
        curves: components.as_ptr() as u64,
    };
    let mut handle = 0;
    assert_eq!(
        unsafe {
            disunity_animation_clip_register(
                fixture.world,
                name.as_ptr() as u64,
                1.0,
                60.0,
                0,
                &curve,
                1,
                &mut handle,
            )
        }
        .code,
        0,
        "a translation curve can author only x"
    );
    assert_eq!(handle, 1, "the first registered clip has a nonzero handle");
    assert_ne!(
        unsafe {
            disunity_animation_clip_register(
                fixture.world,
                name.as_ptr() as u64,
                1.0,
                60.0,
                9,
                &curve,
                1,
                &mut handle,
            )
        }
        .code,
        0,
        "an unknown wrap mode"
    );
}

#[test]
fn a_controller_naming_an_unregistered_clip_is_rejected() {
    let fixture = Fixture::new();
    let name = fixture.text(b"Main");
    let states = [DisunityControllerState {
        short_name_hash: 11,
        full_path_hash: 111,
        clip: 4243,
        speed: 1.0,
    }];
    let mut handle = 0;
    assert_ne!(
        unsafe {
            disunity_animation_controller_register(
                fixture.world,
                name.as_ptr() as u64,
                states.as_ptr(),
                1,
                0,
                &mut handle,
            )
        }
        .code,
        0
    );
}

#[test]
fn diagnostics_start_empty() {
    let fixture = Fixture::new();
    let mut count = 7;
    assert_eq!(
        unsafe { disunity_animator_diagnostics_count(fixture.world, fixture.animator, &mut count) }
            .code,
        0
    );
    assert_eq!(count, 0);
}
