use glam::DVec3;
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ViewConvention, ViewHandedness, Viewport,
};

use super::*;

fn state(eye_x: f64, lens: CameraLens) -> CameraState {
    CameraState {
        pose: CameraPose {
            eye_meters: DVec3::new(eye_x, -10.0, 5.0),
            forward: DVec3::new(0.0, 1.0, 0.0),
            up: DVec3::Z,
        },
        lens,
        viewport: Viewport {
            width: 960,
            height: 540,
        },
        convention: ViewConvention {
            handedness: ViewHandedness::DirectXLeftHanded,
        },
    }
}

fn perspective(eye_x: f64) -> CameraState {
    state(
        eye_x,
        CameraLens::Perspective {
            vertical_fov_radians: 1.0,
            near_meters: 0.3,
            far_meters: 1000.0,
        },
    )
}

fn orthographic() -> CameraState {
    state(
        0.0,
        CameraLens::Orthographic {
            half_height_meters: 5.0,
            near_meters: 0.3,
            far_meters: 1000.0,
        },
    )
}

#[test]
fn a_camera_the_game_presents_a_frame_late_still_starts_the_window() {
    let mut start = CameraStart::default();
    assert_eq!(
        start.next(0, Some(&perspective(1.0))).start,
        None,
        "no objects yet"
    );
    let missing = start.next(1, None);
    assert_eq!(missing.start, None);
    assert!(missing.note.is_some_and(|note| note.contains("no camera")));
    let camera = perspective(2.0);
    assert_eq!(
        start.next(1, Some(&camera)).start,
        Some(scene_camera(&camera).unwrap()),
        "the next frame with objects starts at the camera that has appeared"
    );
}

#[test]
fn a_refused_camera_is_reported_and_a_usable_one_starts_the_window() {
    let mut start = CameraStart::default();
    let refused = start.next(1, Some(&orthographic()));
    assert_eq!(refused.start, None);
    assert!(refused.note.is_some_and(|note| note.contains("not shown")));
    assert!(start.next(1, Some(&perspective(1.0))).start.is_some());
}

#[test]
fn the_window_follows_the_game_camera_as_it_moves() {
    let mut start = CameraStart::default();
    assert!(!start.following(), "navigation owns the opening view");
    assert!(start.next(1, Some(&perspective(1.0))).start.is_some());
    assert!(start.following());
    let moved = perspective(9.0);
    assert_eq!(
        start.next(1, Some(&moved)).start,
        Some(scene_camera(&moved).unwrap()),
        "a moved game camera is shown"
    );
}

#[test]
fn a_changed_lens_alone_is_shown() {
    let mut start = CameraStart::default();
    assert!(start.next(1, Some(&perspective(1.0))).start.is_some());
    let wider = state(
        1.0,
        CameraLens::Perspective {
            vertical_fov_radians: 1.2,
            near_meters: 0.3,
            far_meters: 1000.0,
        },
    );
    assert_eq!(
        start.next(1, Some(&wider)).start,
        Some(scene_camera(&wider).unwrap())
    );
}

#[test]
fn an_unchanged_game_camera_is_sent_once() {
    let mut start = CameraStart::default();
    assert!(start.next(1, Some(&perspective(1.0))).start.is_some());
    let quiet = StartStep {
        usable: true,
        start: None,
        note: None,
    };
    assert_eq!(start.next(1, Some(&perspective(1.0))), quiet);
    assert_eq!(
        start.next(0, Some(&perspective(5.0))),
        StartStep {
            usable: false,
            ..quiet
        },
        "no objects"
    );
}

#[test]
fn a_camera_that_goes_missing_keeps_the_last_one_shown() {
    let mut start = CameraStart::default();
    assert!(start.next(1, Some(&perspective(1.0))).start.is_some());
    let missing = start.next(1, None);
    assert_eq!(missing.start, None);
    assert!(
        missing
            .note
            .is_some_and(|note| note.contains("keeps the last one shown"))
    );
    assert!(start.following(), "the game still owns the view");
    assert!(
        start.next(1, Some(&perspective(1.0))).start.is_none(),
        "the camera that returns unchanged is already shown"
    );
}

#[test]
fn an_unavailable_camera_stays_unusable_until_the_same_camera_returns() {
    let mut start = CameraStart::default();
    let camera = perspective(1.0);
    let adopted = start.next(1, Some(&camera));
    assert!(adopted.usable);
    assert_eq!(adopted.start, Some(scene_camera(&camera).unwrap()));

    for unavailable in [None, Some(orthographic())] {
        let first = start.next(1, unavailable.as_ref());
        assert!(!first.usable);
        assert_eq!(first.start, None);
        assert!(first.note.is_some());
        assert_eq!(
            start.next(1, unavailable.as_ref()),
            StartStep {
                usable: false,
                start: None,
                note: None,
            }
        );
        assert!(start.following(), "the game still owns the view");
        assert_eq!(
            start.next(1, Some(&camera)),
            StartStep {
                usable: true,
                start: None,
                note: None,
            }
        );
    }
}

#[test]
fn each_reason_the_window_keeps_its_view_is_reported_once() {
    let mut start = CameraStart::default();
    let notes: Vec<_> = [None, None, Some(orthographic()), Some(orthographic()), None]
        .iter()
        .filter_map(|game| start.next(1, game.as_ref()).note)
        .collect();
    assert_eq!(notes.len(), 3, "missing, refused, missing again: {notes:?}");
    assert!(notes[0].contains("no camera") && notes[2].contains("no camera"));
    assert!(notes[1].contains("not shown"));
}

#[test]
fn the_first_populated_frame_adopts_the_authored_pose_and_lens() {
    let mut start = CameraStart::default();
    let authored = perspective(7.5);
    let quiet = StartStep {
        usable: false,
        start: None,
        note: None,
    };
    assert_eq!(start.next(0, Some(&authored)), quiet);
    assert!(!start.following(), "navigation still owns the opening view");

    let first = start.next(2, Some(&authored));
    assert_eq!(first.note, None);
    let (pose, lens) = first.start.expect("the first frame with mesh objects");
    assert_eq!(pose.eye_millimeters, [7_500, -10_000, 5_000]);
    assert_eq!(pose.target_millimeters, [7_500, 0, 5_000]);
    assert_eq!(lens.vertical_fov_millidegrees, 57_296);
    assert_eq!(lens.near_plane_millimeters, 300);
    assert_eq!(lens.far_plane_millimeters, 1_000_000);
    assert!(start.following());
    assert_eq!(
        start.next(2, Some(&authored)),
        StartStep {
            usable: true,
            ..quiet
        }
    );
}

#[test]
fn empty_frames_leave_a_camera_move_for_the_next_populated_frame() {
    let mut start = CameraStart::default();
    let first = perspective(2.0);
    let moved = perspective(9.0);
    let quiet = StartStep {
        usable: false,
        start: None,
        note: None,
    };
    assert_eq!(
        start.next(1, Some(&first)).start,
        Some(scene_camera(&first).unwrap())
    );
    assert_eq!(start.next(0, Some(&moved)), quiet);
    assert!(start.following());
    assert_eq!(
        start.next(1, Some(&moved)).start,
        Some(scene_camera(&moved).unwrap())
    );
    assert_eq!(
        start.next(1, Some(&moved)),
        StartStep {
            usable: true,
            ..quiet
        }
    );
}
