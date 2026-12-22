//! The animation ABI: clips and controllers register, an animator's controller,
//! state, speed and pause reach the world, and invalid handles and curves are rejected.

use worldrunner_disunity_ffi::{
    abi::{disunity_error_message, *},
    animation::*,
    camera_layers::disunity_camera_layer_create,
    scheduling::{DisunityAdvance, disunity_world_advance},
};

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
                std::ptr::null(),
                0,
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
                std::ptr::null(),
                0,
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
                std::ptr::null(),
                0,
                &mut handle,
            )
        }
        .code,
        0,
        "an unknown wrap mode"
    );
}

fn register_clip(
    fixture: &Fixture,
    name: &[u8],
    path: &[u8],
    target: u32,
    channels: &[u32],
    handle: &mut u64,
) -> DisunityResult {
    let name = fixture.text(name);
    let path = fixture.text(path);
    let keys = [Fixture::key(0.0, 0.0), Fixture::key(1.0, 1.0)];
    let components: Vec<DisunityCurve> = channels
        .iter()
        .map(|&channel| DisunityCurve {
            channel,
            count: 2,
            keys: keys.as_ptr() as u64,
        })
        .collect();
    let curve = DisunityTransformCurve {
        path: path.as_ptr() as u64,
        target,
        curve_count: components.len() as u32,
        curves: components.as_ptr() as u64,
    };
    unsafe {
        disunity_animation_clip_register(
            fixture.world,
            name.as_ptr() as u64,
            1.0,
            60.0,
            0,
            &curve,
            1,
            std::ptr::null(),
            0,
            handle,
        )
    }
}

#[test]
fn sparse_nonempty_unique_channels_within_target_width_register() {
    let fixture = Fixture::new();
    let mut handle = 0;
    assert_eq!(
        register_clip(
            &fixture,
            b"RotationSparse",
            b"Child",
            1,
            &[3, 1],
            &mut handle
        )
        .code,
        0,
        "a rotation curve can author only w and y, in any order"
    );
    assert_eq!(handle, 1);
    assert_eq!(
        register_clip(&fixture, b"ScaleSparse", b"Child", 2, &[2], &mut handle).code,
        0,
        "a scale curve can author only z"
    );
    assert_eq!(handle, 2);
    assert_eq!(
        unsafe {
            disunity_animation_clip_register(
                fixture.world,
                fixture.text(b"Empty").as_ptr() as u64,
                1.0,
                60.0,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                &mut handle,
            )
        }
        .code,
        0,
        "a clip with no transform curves is still valid"
    );
    assert_eq!(handle, 3);
}

#[test]
fn invalid_transform_channels_fail_without_consuming_a_handle() {
    let fixture = Fixture::new();
    let mut handle = 4242;
    let cases = [
        (0u32, vec![], "a transform curve with no channels"),
        (
            0,
            vec![0, 0],
            "a translation curve with a duplicate channel",
        ),
        (0, vec![3], "a translation curve with channel 3"),
        (1, vec![4], "a rotation curve with channel 4"),
        (2, vec![1, 1, 2], "a scale curve with a duplicate channel"),
    ];
    for (target, channels, label) in cases {
        let result = register_clip(
            &fixture,
            b"Invalid",
            b"Child",
            target,
            &channels,
            &mut handle,
        );
        assert_ne!(result.code, 0, "{label} is rejected");
        assert_eq!(handle, 4242, "{label} leaves the output handle untouched");
    }
    assert_eq!(
        register_clip(&fixture, b"Valid", b"Child", 0, &[0], &mut handle).code,
        0,
        "a valid clip registers after the failures"
    );
    assert_eq!(
        handle, 1,
        "no failed registration consumed the first handle"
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

fn advance(world: u64) {
    let mut work = DisunityAdvance::default();
    assert_eq!(
        unsafe { disunity_world_advance(world, 0, 1, &mut work) }.code,
        0
    );
}

fn register_unsupported(
    fixture: &Fixture,
    name: &[u8],
    records: *const DisunityUnsupportedCurve,
    count: u32,
) -> DisunityResult {
    let name = fixture.text(name);
    let mut handle = 0;
    unsafe {
        disunity_animation_clip_register(
            fixture.world,
            name.as_ptr() as u64,
            1.0,
            60.0,
            0,
            std::ptr::null(),
            0,
            records,
            count,
            &mut handle,
        )
    }
}

fn last_error(fixture: &Fixture) -> String {
    let mut buffer = [0u8; 256];
    let mut length = 0;
    assert_eq!(
        unsafe {
            disunity_error_message(
                fixture.world,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut length,
            )
        }
        .code,
        0
    );
    String::from_utf8(buffer[..length as usize].to_vec()).expect("error message is UTF-8")
}

#[test]
fn unsupported_curves_reject_bad_descriptions() {
    let fixture = Fixture::new();
    assert_ne!(
        register_unsupported(&fixture, b"Unsupported", std::ptr::null(), 1).code,
        0,
        "a null unsupported pointer for a nonzero count is rejected"
    );
    let bad = [255u8, 0];
    let bad_record = DisunityUnsupportedCurve {
        text: bad.as_ptr() as u64,
    };
    assert_ne!(
        register_unsupported(&fixture, b"Unsupported", &bad_record, 1).code,
        0,
        "an unsupported description that is not UTF-8 is rejected"
    );
    let message = last_error(&fixture);
    assert!(
        message.contains("unsupported"),
        "the non-UTF-8 error names the unsupported description: {message}"
    );
    let null_record = DisunityUnsupportedCurve { text: 0 };
    assert_ne!(
        register_unsupported(&fixture, b"Unsupported", &null_record, 1).code,
        0,
        "an unsupported description with a null text pointer is rejected"
    );
    let message = last_error(&fixture);
    assert!(
        message.contains("unsupported"),
        "the null text error names the unsupported description: {message}"
    );
}

#[test]
fn unsupported_curves_register_and_report_as_diagnostics_after_advance() {
    let fixture = Fixture::new();
    let unsupported = fixture.text(b"a float curve of m_Materials on Body");
    let record = DisunityUnsupportedCurve {
        text: unsupported.as_ptr() as u64,
    };
    let mut handle = 0;
    let name = fixture.text(b"Unsupported");
    assert_eq!(
        unsafe {
            disunity_animation_clip_register(
                fixture.world,
                name.as_ptr() as u64,
                1.0,
                60.0,
                0,
                std::ptr::null(),
                0,
                &record,
                1,
                &mut handle,
            )
        }
        .code,
        0,
        "a clip with one unsupported description registers"
    );
    let clip = handle;
    let controller = fixture.controller(clip);
    assert_eq!(
        disunity_animator_controller_write(fixture.world, fixture.animator, controller).code,
        0
    );
    let mut count = 99;
    assert_eq!(
        unsafe { disunity_animator_diagnostics_count(fixture.world, fixture.animator, &mut count) }
            .code,
        0
    );
    assert_eq!(count, 0, "no evaluation yet");
    advance(fixture.world);
    assert_eq!(
        unsafe { disunity_animator_diagnostics_count(fixture.world, fixture.animator, &mut count) }
            .code,
        0
    );
    assert_eq!(
        count, 1,
        "the unsupported curve is reported after evaluation"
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

#[test]
fn play_fixed_enters_a_state_at_a_fixed_time() {
    let fixture = Fixture::new();
    let controller = fixture.controller(fixture.slide_clip());
    assert_eq!(
        disunity_animator_controller_write(fixture.world, fixture.animator, controller).code,
        0
    );
    assert_eq!(
        disunity_animator_play_fixed(fixture.world, fixture.animator, 111, 0.5).code,
        0
    );
    let state = fixture.state();
    assert_eq!(state.short_name_hash, 11);
    assert_eq!(state.time, 0.5);
    assert_eq!(state.normalized_time, 0.5);
    assert_ne!(
        disunity_animator_play_fixed(fixture.world, fixture.animator, 11, f32::NAN).code,
        0,
        "a non-finite fixed time is rejected"
    );
    assert_ne!(
        disunity_animator_play_fixed(fixture.world, fixture.animator, 999, 0.5).code,
        0,
        "an unknown state hash"
    );
}

#[test]
fn has_state_reads_from_the_world() {
    let fixture = Fixture::new();
    let mut has = 7;
    assert_eq!(
        unsafe { disunity_animator_has_state(fixture.world, fixture.animator, 11, &mut has) }.code,
        0
    );
    assert_eq!(has, 0, "no controller yet");
    let controller = fixture.controller(fixture.slide_clip());
    assert_eq!(
        disunity_animator_controller_write(fixture.world, fixture.animator, controller).code,
        0
    );
    assert_eq!(
        unsafe { disunity_animator_has_state(fixture.world, fixture.animator, 22, &mut has) }.code,
        0
    );
    assert_eq!(has, 1, "the short name hash of the second state");
    assert_eq!(
        unsafe { disunity_animator_has_state(fixture.world, fixture.animator, 222, &mut has) }.code,
        0
    );
    assert_eq!(has, 1, "the full path hash of the second state");
    assert_eq!(
        unsafe { disunity_animator_has_state(fixture.world, fixture.animator, 999, &mut has) }.code,
        0
    );
    assert_eq!(has, 0, "an unknown hash");
    assert_ne!(
        unsafe {
            disunity_animator_has_state(fixture.world, fixture.animator, 11, std::ptr::null_mut())
        }
        .code,
        0,
        "a null output is rejected"
    );
    assert_ne!(
        unsafe { disunity_animator_has_state(fixture.world, 999_999, 11, &mut has) }.code,
        0,
        "an unknown animator handle"
    );
}
