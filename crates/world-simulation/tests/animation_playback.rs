//! An animator plays its controller's state in the world: the state's clip is sampled at the
//! state time and written to the local transforms of the objects its curves name, after
//! `Update` and before `LateUpdate`. The rig is synthetic: an animator object with a hip bone and
//! a knee bone below it, a looping one-second clip that slides the hip along x and turns the knee
//! a quarter turn about z, and a skinned body whose root bone is the hip.

use std::f32::consts::FRAC_1_SQRT_2;

use glam::{Mat4, Quat, Vec3};
use worldrunner_world_simulation::animation::{
    AnimationClip, AnimationDiagnostic, AnimatorController, ControllerState, Curve, CurveTarget,
    Key, TransformCurve, WeightedMode, WrapMode,
};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, RendererMesh};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{
    Advance, CallbackOutcome, ComponentDesc, ComponentError, ComponentHandle, LocalTransform,
    MeshRenderer, ObjectHandle, ParentSpace, RendererKind, ScriptMessage, SkinBinding, SkinRoot,
    TimeSpan, World, WorldError,
};

mod graphics_world;
use graphics_world::{camera, material, object, render_texture, renderer, shader, snapshot, world};

const SWING: i32 = 0x5157_1a6e;
const SWING_PATH: i32 = 0x2b0c_77d1;
const HOLD: i32 = 0x0e1d_0f33;
const MESH: u64 = (1 << 41) + 11;
const PROP: u64 = (1 << 41) + 12;
const QUARTER: f32 = std::f32::consts::FRAC_PI_2;

/// A curve whose segments are straight lines through `points`: each key's slopes are those of
/// the segments it joins, so the Hermite segment between two keys is the line itself.
fn line(points: &[(f32, f32)]) -> Curve {
    let slope = |a: (f32, f32), b: (f32, f32)| (b.1 - a.1) / (b.0 - a.0);
    let keys = (0..points.len())
        .map(|i| {
            let before = i.checked_sub(1).map(|j| slope(points[j], points[i]));
            let after = points.get(i + 1).map(|&next| slope(points[i], next));
            Key {
                time: points[i].0,
                value: points[i].1,
                in_slope: before.or(after).unwrap_or(0.0),
                out_slope: after.or(before).unwrap_or(0.0),
                in_weight: 1.0 / 3.0,
                out_weight: 1.0 / 3.0,
                weighted_mode: WeightedMode::None,
            }
        })
        .collect();
    Curve { keys }
}

fn constant(value: f32) -> Curve {
    line(&[(0.0, value), (1.0, value)])
}

/// The hip slides from x 0 to x 2 over the second, at height 1; the knee turns from rest to a
/// quarter turn about z. Both rotation keys are unit quaternions.
fn swing_clip() -> AnimationClip {
    let hip = CurveTarget::Translation([
        Some(line(&[(0.0, 0.0), (1.0, 2.0)])),
        Some(constant(1.0)),
        Some(constant(0.0)),
    ]);
    let knee = CurveTarget::Rotation([
        Some(constant(0.0)),
        Some(constant(0.0)),
        Some(line(&[(0.0, 0.0), (1.0, FRAC_1_SQRT_2)])),
        Some(line(&[(0.0, 1.0), (1.0, FRAC_1_SQRT_2)])),
    ]);
    AnimationClip {
        name: "Swing".into(),
        length: 1.0,
        frame_rate: 60.0,
        wrap: WrapMode::Loop,
        curves: vec![
            TransformCurve {
                path: "Hip".into(),
                target: hip,
            },
            TransformCurve {
                path: "Hip/Knee".into(),
                target: knee,
            },
        ],
        unsupported: Vec::new(),
    }
}

/// A rig on its own: the animator object at x 5, the hip one unit above it and the knee one unit
/// above the hip, both at rest.
struct Rig {
    root: ObjectHandle,
    animator: ComponentHandle,
    hip: ObjectHandle,
    knee: ObjectHandle,
}

fn named(world: &mut World, name: &str, parent: ObjectHandle, position: Vec3) -> ObjectHandle {
    let made = object(world, 0, position, Quat::IDENTITY);
    world.set_object_text(made, false, name.into()).unwrap();
    world
        .set_parent(made, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    made
}

fn rig(world: &mut World) -> Rig {
    let root = object(world, 0, Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY);
    let animator = world
        .add_component(root, ComponentDesc::Animator { enabled: true })
        .unwrap();
    let hip = named(world, "Hip", root, Vec3::new(0.0, 1.0, 0.0));
    let knee = named(world, "Knee", hip, Vec3::new(0.0, 1.0, 0.0));
    Rig {
        root,
        animator,
        hip,
        knee,
    }
}

/// A world with two rigs that share one controller whose only state plays the swing clip.
struct Scene {
    world: World,
    rigs: [Rig; 2],
}

fn scene() -> Scene {
    let mut world = world();
    let clip = world.add_animation_clip(swing_clip()).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Rig Controller".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rigs = [rig(&mut world), rig(&mut world)];
    for rig in &rigs {
        world
            .set_animator_controller(rig.animator, Some(controller))
            .unwrap();
    }
    Scene { world, rigs }
}

/// Advances one frame of a quarter second; the world holds no scripts, so it completes at once.
fn frame(world: &mut World) {
    let work = world.advance(TimeSpan::new(1, 4).unwrap()).unwrap();
    assert!(matches!(work, Advance::Complete(_)), "{work:?}");
}

/// Advances one frame of a quarter second, answering every script callback, and gives the
/// message of each `Update` and `LateUpdate` callback with the x of `watched` while it ran.
fn frame_watching(world: &mut World, watched: ObjectHandle) -> Vec<(ScriptMessage, f32)> {
    let mut seen = Vec::new();
    let mut work = world.advance(TimeSpan::new(1, 4).unwrap()).unwrap();
    while let Advance::Callback(callback) = work {
        if matches!(
            callback.message,
            ScriptMessage::Update | ScriptMessage::LateUpdate
        ) {
            let x = world.local_transform(watched).unwrap().translation.x;
            seen.push((callback.message, x));
        }
        work = world
            .resume(callback.ticket, CallbackOutcome::Returned)
            .unwrap();
    }
    assert!(matches!(work, Advance::Complete(_)), "{work:?}");
    seen
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

/// Asserts the hip and knee of `rig` hold the clip's pose at clip time `at`.
fn assert_pose(world: &World, rig: &Rig, at: f32) {
    let hip = world.local_transform(rig.hip).unwrap();
    assert!(
        hip.translation
            .abs_diff_eq(Vec3::new(2.0 * at, 1.0, 0.0), 1e-5),
        "hip at {at}: {:?}",
        hip.translation
    );
    let knee = world.local_transform(rig.knee).unwrap();
    // Each component follows its own curve and the sampled quaternion is normalized.
    let expected = Quat::from_xyzw(
        0.0,
        0.0,
        FRAC_1_SQRT_2 * at,
        1.0 - (1.0 - FRAC_1_SQRT_2) * at,
    )
    .normalize();
    assert!(
        knee.rotation.abs_diff_eq(expected, 1e-5),
        "knee at {at}: {:?} against {expected:?}",
        knee.rotation
    );
    assert_eq!(
        knee.translation,
        Vec3::new(0.0, 1.0, 0.0),
        "a channel the clip does not animate keeps its value"
    );
}

fn assert_time(world: &World, rig: &Rig, time: f64) {
    let state = world
        .animator_state(rig.animator)
        .unwrap()
        .expect("a state");
    assert_eq!(state.short_name_hash, SWING);
    assert_eq!(state.full_path_hash, SWING_PATH);
    assert!((state.time - time).abs() < 1e-9, "{state:?} against {time}");
    assert!(
        (state.normalized_time - time).abs() < 1e-9,
        "a one-second clip"
    );
    assert!(close(state.length, 1.0) && state.looping);
    let clip = world.animation_clip(state.clip.expect("a clip")).unwrap();
    assert_eq!(clip.name, "Swing");
}

#[test]
fn the_state_clip_drives_the_bones_at_the_start_midpoint_and_loop_boundary() {
    let Scene { mut world, rigs } = scene();
    let rig = &rigs[0];
    frame(&mut world);
    assert_time(&world, rig, 0.0);
    assert_pose(&world, rig, 0.0);
    frame(&mut world);
    frame(&mut world);
    assert_time(&world, rig, 0.5);
    assert_pose(&world, rig, 0.5);
    let knee = world.local_transform(rig.knee).unwrap().rotation;
    assert!(
        knee.abs_diff_eq(Quat::from_rotation_z(QUARTER / 2.0), 1e-5),
        "halfway between rest and a quarter turn is an eighth turn: {knee:?}"
    );
    frame(&mut world);
    frame(&mut world);
    assert_time(&world, rig, 1.0);
    assert_pose(&world, rig, 0.0);
    frame(&mut world);
    assert_pose(&world, rig, 0.25);
    assert!(world.animator_diagnostics(rig.animator).unwrap().is_empty());
}

#[test]
fn sparse_translation_channels_preserve_the_current_unanimated_axes() {
    let mut world = world();
    let rig = rig(&mut world);
    let before = world.local_transform(rig.hip).unwrap().translation;
    let mut clip = swing_clip();
    clip.curves[0].target =
        CurveTarget::Translation([Some(line(&[(0.0, 0.0), (1.0, 2.0)])), None, None]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Sparse".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    frame(&mut world);
    frame(&mut world);
    frame(&mut world);
    let after = world.local_transform(rig.hip).unwrap().translation;
    assert_eq!(after.x.to_bits(), 1.0_f32.to_bits());
    assert_eq!(after.y.to_bits(), before.y.to_bits());
    assert_eq!(after.z.to_bits(), before.z.to_bits());
}

#[test]
fn update_sees_the_last_frame_pose_and_late_update_sees_this_frame_pose() {
    let Scene { mut world, rigs } = scene();
    let watcher = object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    let script = ComponentDesc::Script {
        assembly: "Example".into(),
        type_name: "Watcher".into(),
    };
    world.add_component(watcher, script).unwrap();
    let hip = rigs[0].hip;
    let frames: Vec<_> = (0..3).map(|_| frame_watching(&mut world, hip)).collect();
    let (update, late) = (ScriptMessage::Update, ScriptMessage::LateUpdate);
    assert_eq!(
        frames,
        [
            vec![(update, 0.0), (late, 0.0)],
            vec![(update, 0.0), (late, 0.5)],
            vec![(update, 0.5), (late, 1.0)],
        ]
    );
}

#[test]
fn pausing_one_instance_leaves_the_other_advancing() {
    let Scene { mut world, rigs } = scene();
    frame(&mut world);
    world.set_animator_speed(rigs[1].animator, 0.0).unwrap();
    frame(&mut world);
    frame(&mut world);
    assert_time(&world, &rigs[0], 0.5);
    assert_pose(&world, &rigs[0], 0.5);
    assert_time(&world, &rigs[1], 0.0);
    assert_pose(&world, &rigs[1], 0.0);
    world.set_animator_speed(rigs[1].animator, 1.0).unwrap();
    frame(&mut world);
    assert_time(&world, &rigs[1], 0.25);
    assert_pose(&world, &rigs[1], 0.25);
}

#[test]
fn a_disabled_animator_neither_advances_nor_writes() {
    let Scene { mut world, rigs } = scene();
    frame(&mut world);
    world
        .set_component(rigs[1].animator, ComponentDesc::Animator { enabled: false })
        .unwrap();
    let moved = LocalTransform {
        translation: Vec3::new(9.0, 9.0, 9.0),
        ..LocalTransform::default()
    };
    world.set_local_transform(rigs[1].hip, moved).unwrap();
    frame(&mut world);
    assert_time(&world, &rigs[1], 0.0);
    assert_eq!(world.local_transform(rigs[1].hip).unwrap(), moved);
    assert_time(&world, &rigs[0], 0.25);
}

#[test]
fn play_at_a_normalized_time_gives_that_pose_on_the_next_evaluation() {
    let Scene { mut world, rigs } = scene();
    frame(&mut world);
    world.set_animator_speed(rigs[1].animator, 0.0).unwrap();
    for rig in &rigs {
        world.play_animator_state(rig.animator, SWING, 0.5).unwrap();
    }
    frame(&mut world);
    for rig in &rigs {
        assert_time(&world, rig, 0.5);
        assert_pose(&world, rig, 0.5);
    }
    frame(&mut world);
    assert_time(&world, &rigs[0], 0.75);
    assert_time(&world, &rigs[1], 0.5);
    world
        .play_animator_state(rigs[0].animator, SWING_PATH, 0.25)
        .unwrap();
    frame(&mut world);
    assert_pose(&world, &rigs[0], 0.25);
}

#[test]
fn play_names_a_state_of_the_controller() {
    let Scene { mut world, rigs } = scene();
    assert_eq!(
        world.play_animator_state(rigs[0].animator, HOLD, 0.0),
        Err(WorldError::InvalidComponent(
            ComponentError::InvalidAnimation(
                "the animator's controller has no state with this hash"
            )
        ))
    );
    let plain = object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    let listener = world
        .add_component(plain, ComponentDesc::AudioListener { enabled: true })
        .unwrap();
    assert_eq!(
        world.play_animator_state(listener, SWING, 0.0),
        Err(WorldError::InvalidComponent(ComponentError::KindMismatch))
    );
}

/// The rendered matrix of the renderer that draws `mesh` in `drawn`.
fn drawn_at(drawn: &GraphicsSnapshot, mesh: u64) -> Mat4 {
    let view = (drawn.renderers.iter())
        .find(|view| view.mesh == RendererMesh::Asset(mesh))
        .unwrap_or_else(|| panic!("mesh {mesh} is drawn: {:?}", drawn.renderers));
    Mat4::from_cols_array(&view.local_to_world)
}

/// Halfway through the clip the skinned body, rooted at the hip, is drawn one unit along x
/// from where it was bound, and a prop under the knee is drawn where the knee now is.
#[test]
fn the_drawn_meshes_follow_the_animated_bones() {
    let Scene { mut world, rigs } = scene();
    let rig = &rigs[0];
    let shader = shader(&mut world, "Draw");
    let material = material(&mut world, shader);
    let body = named(&mut world, "Body", rig.root, Vec3::ZERO);
    let rest = world.world_matrix(body).unwrap();
    let pose = world.world_matrix(rig.hip).unwrap().inverse() * rest;
    let mut skinned = MeshRenderer::of_kind(RendererKind::Skinned);
    skinned.material_count = 1;
    skinned.slot_materials = vec![Some(material)];
    skinned.skin = SkinBinding {
        drawn_mesh: MESH,
        root: Some(SkinRoot {
            bone: rig.hip,
            bind_pose: pose.to_cols_array(),
        }),
    };
    world
        .add_component(body, ComponentDesc::MeshRenderer(skinned))
        .unwrap();
    let prop = renderer(&mut world, 0, PROP, vec![Some(material)]);
    world
        .set_parent(prop, Some(rig.knee), ParentSpace::KeepLocal)
        .unwrap();
    for _ in 0..3 {
        frame(&mut world);
    }
    let target = render_texture(&mut world, [8, 8]);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    let drawn = snapshot(&mut world);
    let slid = Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0)) * rest;
    let body_at = drawn_at(&drawn, MESH);
    assert!(
        body_at.abs_diff_eq(slid, 1e-5),
        "{body_at:?} against {slid:?}"
    );
    let knee = Mat4::from_rotation_translation(
        Quat::from_rotation_z(QUARTER / 2.0),
        Vec3::new(6.0, 2.0, 0.0),
    );
    let prop_at = drawn_at(&drawn, PROP);
    assert!(
        prop_at.abs_diff_eq(knee, 1e-5),
        "{prop_at:?} against {knee:?}"
    );
}

#[test]
fn an_inert_clip_is_told_apart_from_a_still_pose() {
    let mut world = world();
    let mut inert = swing_clip();
    inert.curves[0].path = "Pelvis".into();
    inert.unsupported = vec!["a float curve of m_Materials.Array.data[0] on Body".into()];
    let mut still = swing_clip();
    still.curves.truncate(1);
    still.curves[0].target = CurveTarget::Translation([
        Some(constant(0.0)),
        Some(constant(1.0)),
        Some(constant(0.0)),
    ]);
    let rigs = [rig(&mut world), rig(&mut world)];
    for (rig, clip) in rigs.iter().zip([inert, still]) {
        let clip = world.add_animation_clip(clip).unwrap();
        let controller = world
            .add_animator_controller(AnimatorController {
                name: "Single".into(),
                states: vec![ControllerState {
                    short_name_hash: HOLD,
                    full_path_hash: HOLD,
                    clip: Some(clip),
                    speed: 1.0,
                }],
                default_state: 0,
            })
            .unwrap();
        world
            .set_animator_controller(rig.animator, Some(controller))
            .unwrap();
    }
    frame(&mut world);
    frame(&mut world);
    assert_eq!(
        world.animator_diagnostics(rigs[0].animator).unwrap(),
        [
            AnimationDiagnostic::UnsupportedCurve(
                "a float curve of m_Materials.Array.data[0] on Body".into()
            ),
            AnimationDiagnostic::UnresolvedPath("Pelvis".into()),
        ]
    );
    assert!(
        world
            .animator_diagnostics(rigs[1].animator)
            .unwrap()
            .is_empty()
    );
    let hip = world.local_transform(rigs[1].hip).unwrap();
    assert_eq!(hip.translation, Vec3::new(0.0, 1.0, 0.0));
}

#[test]
fn a_clip_whose_keys_are_out_of_order_or_not_finite_is_refused() {
    let mut world = world();
    let mut unordered = swing_clip();
    unordered.curves[0].target = CurveTarget::Translation([
        Some(line(&[(0.0, 0.0), (1.0, 2.0)])),
        Some(Curve {
            keys: vec![
                Key {
                    time: 0.5,
                    value: 0.0,
                    in_slope: 0.0,
                    out_slope: 0.0,
                    in_weight: 1.0 / 3.0,
                    out_weight: 1.0 / 3.0,
                    weighted_mode: WeightedMode::None,
                },
                Key {
                    time: 0.25,
                    value: 0.0,
                    in_slope: 0.0,
                    out_slope: 0.0,
                    in_weight: 1.0 / 3.0,
                    out_weight: 1.0 / 3.0,
                    weighted_mode: WeightedMode::None,
                },
            ],
        }),
        Some(constant(0.0)),
    ]);
    let mut unbounded = swing_clip();
    unbounded.length = f32::INFINITY;
    let mut empty = swing_clip();
    empty.curves[1].target = CurveTarget::Scale([
        Some(Curve { keys: Vec::new() }),
        Some(constant(1.0)),
        Some(constant(1.0)),
    ]);
    for clip in [unordered, unbounded, empty] {
        assert!(
            matches!(
                world.add_animation_clip(clip),
                Err(WorldError::InvalidComponent(
                    ComponentError::InvalidAnimation(_)
                ))
            ),
            "refused"
        );
    }
}

#[test]
fn pause_and_resume_hold_only_the_selected_animators_state_time() {
    let Scene { mut world, rigs } = scene();
    frame(&mut world);
    frame(&mut world);
    world.pause_animator(rigs[1].animator).unwrap();
    frame(&mut world);
    frame(&mut world);
    assert_time(&world, &rigs[0], 0.75);
    assert_time(&world, &rigs[1], 0.25);
    assert_pose(&world, &rigs[1], 0.25);

    world.resume_animator(rigs[1].animator).unwrap();
    frame(&mut world);
    assert_time(&world, &rigs[1], 0.5);
    assert_pose(&world, &rigs[1], 0.5);
}

#[test]
fn ping_pong_wrap_reverses_the_pose_without_reversing_state_time() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.wrap = WrapMode::PingPong;
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Ping Pong".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    for _ in 0..7 {
        frame(&mut world);
    }
    assert_time(&world, &rig, 1.5);
    assert_pose(&world, &rig, 0.5);
}

#[test]
fn weighted_key_tangents_use_the_bezier_curve_shape() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.curves[0].target = CurveTarget::Translation([
        Some(Curve {
            keys: vec![
                Key {
                    time: 0.0,
                    value: 0.0,
                    in_slope: 0.0,
                    out_slope: 4.0,
                    in_weight: 1.0 / 3.0,
                    out_weight: 0.25,
                    weighted_mode: WeightedMode::Out,
                },
                Key {
                    time: 1.0,
                    value: 1.0,
                    in_slope: 0.0,
                    out_slope: 0.0,
                    in_weight: 0.25,
                    out_weight: 1.0 / 3.0,
                    weighted_mode: WeightedMode::In,
                },
            ],
        }),
        Some(constant(1.0)),
        Some(constant(0.0)),
    ]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Weighted".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    for _ in 0..3 {
        frame(&mut world);
    }
    let sampled = world.local_transform(rig.hip).unwrap().translation.x;
    assert!(close(sampled, 0.875), "weighted Bezier sample: {sampled}");
}

#[test]
fn play_at_a_fixed_time_gives_that_pose_on_the_next_evaluation() {
    let Scene { mut world, rigs } = scene();
    frame(&mut world);
    world
        .play_animator_state_in_fixed_time(rigs[0].animator, SWING, 0.5)
        .unwrap();
    frame(&mut world);
    assert_time(&world, &rigs[0], 0.5);
    assert_pose(&world, &rigs[0], 0.5);
    world
        .play_animator_state_in_fixed_time(rigs[0].animator, SWING_PATH, 0.25)
        .unwrap();
    frame(&mut world);
    assert_pose(&world, &rigs[0], 0.25);
}

#[test]
fn play_at_a_fixed_time_refuses_non_finite_and_unknown_states() {
    let Scene { mut world, rigs } = scene();
    assert!(
        world
            .play_animator_state_in_fixed_time(rigs[0].animator, SWING, f32::NAN)
            .is_err()
    );
    assert!(
        world
            .play_animator_state_in_fixed_time(rigs[0].animator, HOLD, 0.5)
            .is_err()
    );
}

#[test]
fn animator_has_state_matches_short_and_full_path_hashes() {
    let Scene { mut world, rigs } = scene();
    assert!(world.animator_has_state(rigs[0].animator, SWING).unwrap());
    assert!(
        world
            .animator_has_state(rigs[0].animator, SWING_PATH)
            .unwrap()
    );
    assert!(!world.animator_has_state(rigs[0].animator, HOLD).unwrap());
    let plain = object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    let animator = world
        .add_component(plain, ComponentDesc::Animator { enabled: true })
        .unwrap();
    assert!(!world.animator_has_state(animator, SWING).unwrap());
}

#[test]
fn play_in_fixed_time_takes_seconds_on_a_two_second_clip() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.length = 2.0;
    clip.curves.truncate(1);
    clip.curves[0].target =
        CurveTarget::Translation([Some(line(&[(0.0, 0.0), (2.0, 4.0)])), None, None]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Two Seconds".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    world
        .play_animator_state_in_fixed_time(rig.animator, SWING, 0.5)
        .unwrap();
    frame(&mut world);
    let state = world
        .animator_state(rig.animator)
        .unwrap()
        .expect("a state");
    assert!((state.time - 0.5).abs() < 1e-9, "{state:?}");
    assert!((state.normalized_time - 0.25).abs() < 1e-9, "{state:?}");
    let x = world.local_transform(rig.hip).unwrap().translation.x;
    assert!(close(x, 1.0), "half a second into the clip: {x}");
}

fn weighted_key(time: f32, value: f32, in_slope: f32, out_slope: f32, mode: WeightedMode) -> Key {
    Key {
        time,
        value,
        in_slope,
        out_slope,
        in_weight: 0.25,
        out_weight: 0.25,
        weighted_mode: mode,
    }
}

#[test]
fn a_weighted_curve_with_extreme_slopes_stays_finite() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.curves[0].target = CurveTarget::Translation([
        Some(Curve {
            keys: vec![
                weighted_key(0.0, 0.0, 0.0, f32::MAX, WeightedMode::Out),
                weighted_key(1.0, 1.0, -f32::MAX, 0.0, WeightedMode::In),
            ],
        }),
        Some(constant(1.0)),
        Some(constant(0.0)),
    ]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Extreme".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    for _ in 0..3 {
        frame(&mut world);
    }
    let x = world.local_transform(rig.hip).unwrap().translation.x;
    assert!(x.is_finite(), "extreme weighted slopes stay finite: {x}");
    assert!(x >= 0.0 && x <= 1.0, "the sample stays between the keys: {x}");
    let state = world
        .animator_state(rig.animator)
        .unwrap()
        .expect("a state");
    assert_eq!(state.time, 0.5, "the animator keeps advancing");
}

#[test]
fn a_clip_whose_first_key_is_after_zero_reaches_its_final_pose() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.length = 1.0;
    clip.wrap = WrapMode::Clamp;
    clip.curves.truncate(1);
    clip.curves[0].target = CurveTarget::Translation([
        Some(line(&[(0.5, 0.0), (1.5, 2.0)])),
        Some(constant(1.0)),
        Some(constant(0.0)),
    ]);
    assert!(
        world.add_animation_clip(clip.clone()).is_err(),
        "a key past the clip length is refused"
    );
    clip.length = 1.5;
    let added = world.add_animation_clip(clip.clone()).unwrap();
    // A length of 1.0 for this clip is the span of its keys (1.5 - 0.5),
    // but sampling covers [0, length] in absolute key time, so the final
    // pose is reached only once the length covers the last key's time.
    let mut span_only = clip;
    span_only.length = 1.0;
    assert!(
        world.add_animation_clip(span_only).is_err(),
        "a clip whose length is only the key span is refused"
    );
    let clip = added;
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Offset".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    for _ in 0..7 {
        frame(&mut world);
    }
    let x = world.local_transform(rig.hip).unwrap().translation.x;
    assert!(close(x, 2.0), "the final pose is reached: {x}");
}

#[test]
fn a_sparse_quaternion_curve_holds_while_paused() {
    let mut world = world();
    let mut clip = swing_clip();
    clip.wrap = WrapMode::Clamp;
    clip.curves.truncate(1);
    clip.curves[0].target = CurveTarget::Rotation([
        Some(line(&[(0.0, 0.0), (1.0, 0.5)])),
        None,
        None,
        None,
    ]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Sparse Rotation".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    frame(&mut world);
    frame(&mut world);
    world.pause_animator(rig.animator).unwrap();
    let paused = world.local_transform(rig.hip).unwrap().rotation;
    assert!(
        paused.x.abs() > 0.0,
        "the animated channel moves before pause: {paused:?}"
    );
    for _ in 0..3 {
        frame(&mut world);
    }
    let held = world.local_transform(rig.hip).unwrap().rotation;
    assert_eq!(
        held.to_array(),
        paused.to_array(),
        "a paused sparse rotation holds"
    );
}

#[test]
fn a_sparse_rotation_with_an_animated_channel_holds_while_paused() {
    // The animated channel is held at its paused value: the first frame after the
    // assignment samples time 0 (hold), and the next one advances to 0.25. Pausing
    // there keeps x at 0.125 while the unanimated channels come from the current
    // rotation, so normalizing must not drift the held pose.
    let mut world = world();
    let mut clip = swing_clip();
    clip.wrap = WrapMode::Clamp;
    clip.curves.truncate(1);
    clip.curves[0].target = CurveTarget::Rotation([
        Some(line(&[(0.0, 0.0), (1.0, 0.5)])),
        None,
        None,
        None,
    ]);
    let clip = world.add_animation_clip(clip).unwrap();
    let controller = world
        .add_animator_controller(AnimatorController {
            name: "Sparse Rotation".into(),
            states: vec![ControllerState {
                short_name_hash: SWING,
                full_path_hash: SWING_PATH,
                clip: Some(clip),
                speed: 1.0,
            }],
            default_state: 0,
        })
        .unwrap();
    let rig = rig(&mut world);
    world
        .set_animator_controller(rig.animator, Some(controller))
        .unwrap();
    frame(&mut world);
    frame(&mut world);
    world.pause_animator(rig.animator).unwrap();
    let paused = world.local_transform(rig.hip).unwrap().rotation;
    assert!(
        paused.x.abs() > 0.0,
        "the animated channel has moved before pause: {paused:?}"
    );
    for _ in 0..3 {
        frame(&mut world);
    }
    let held = world.local_transform(rig.hip).unwrap().rotation;
    assert_eq!(
        held.to_array(),
        paused.to_array(),
        "a paused sparse rotation holds"
    );
}
