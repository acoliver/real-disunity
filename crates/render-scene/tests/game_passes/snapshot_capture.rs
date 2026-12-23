//! A game that samples the opaque snapshots in a frame whose shadows are fitted by a same-frame
//! capture. The capture submits the whole frame as its suffix, so the snapshots the frame
//! writes, including the device depth only a game reads, are part of its write contract.
use super::fixture::{Rig, SIZE, quad_scene};
use super::shadowed::{capture, shadowed};
use super::snapshot_game::{FRAME_PASS, Fill, Plan, SnapGame, TRANSPARENT_PASS};
use worldrunner_render_scene::compositor::SnapshotReads;

const DEPTHS: SnapshotReads = SnapshotReads {
    linear_depth: true,
    device_depth: true,
    ..SnapshotReads::NONE
};

fn plan() -> Plan {
    Plan {
        depth_to_frame: true,
        ..Plan::default()
    }
}

fn assert_resized_coverage(old_image: &[[u8; 4]], new_image: &[[u8; 4]], resized: [u32; 2]) {
    let uncovered = [255, 255, 0, 255];
    let old_covered = old_image
        .iter()
        .filter(|pixel| **pixel != uncovered)
        .count() as u64;
    let new_covered = new_image
        .iter()
        .filter(|pixel| **pixel != uncovered)
        .count() as u64;
    // At 48 px / (2 * 4 m), the 6 m quad spans 36 pixels for either viewport width.
    assert_eq!(
        old_covered, new_covered,
        "projection keeps the quad's pixel span"
    );
    assert!(
        old_covered * u64::from(resized[0] * resized[1])
            > new_covered * u64::from(SIZE[0] * SIZE[1]),
        "the same projected quad covers a smaller fraction of the wider frame"
    );
}

#[test]
fn a_same_frame_capture_admits_the_snapshot_writes_of_a_game_that_reads_them() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (inventory, seen) = SnapGame::inventory(DEPTHS, plan());
    let mut unshadowed = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    });
    let reference = unshadowed.render().unwrap();
    assert_ne!(
        Rig::pixel(&reference, 32, 24),
        Rig::pixel(&reference, 3, 20),
        "the covered and uncovered pixels differ in the reference"
    );
    assert_eq!(Rig::pixel(&reference, 3, 20), [255, 255, 0, 255]);

    let (inventory, shadowed_seen) = SnapGame::inventory(DEPTHS, plan());
    let (mut rig, mut scene) = shadowed(inventory);
    for frame in 0..3 {
        let image = capture(&mut rig, &mut scene, frame);
        assert_eq!(image, reference, "frame {frame}");
    }
    assert_eq!(shadowed_seen.lock().unwrap().recorded, [FRAME_PASS; 3]);
    assert_eq!(seen.lock().unwrap().recorded, [FRAME_PASS]);
    assert!(
        shadowed_seen.lock().unwrap().lent.iter().all(Result::is_ok),
        "every frame lent its snapshots"
    );
}

#[test]
fn a_same_frame_capture_runs_the_snapshot_readers_before_the_transparent_passes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let both = || Plan {
        fill: Fill::AfterTransparent,
        ..plan()
    };
    let (inventory, seen) = SnapGame::inventory(DEPTHS, both());
    let mut unshadowed = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    });
    let reference = unshadowed.render().unwrap();
    let order = [FRAME_PASS, TRANSPARENT_PASS];
    assert_eq!(seen.lock().unwrap().recorded, order);

    let (inventory, shadowed_seen) = SnapGame::inventory(DEPTHS, both());
    let (mut rig, mut scene) = shadowed(inventory);
    for frame in 0..3 {
        let image = capture(&mut rig, &mut scene, frame);
        assert_eq!(image, reference, "frame {frame}");
    }
    assert_eq!(
        shadowed_seen.lock().unwrap().recorded,
        [FRAME_PASS, TRANSPARENT_PASS].repeat(3)
    );
}

#[test]
fn resize_capture_restore() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (inventory, old_seen) = SnapGame::inventory(DEPTHS, plan());
    let mut old_reference = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    });
    let old_image = old_reference.render().unwrap();
    assert_eq!(
        Rig::pixel(&old_image, 3, 20),
        [255, 255, 0, 255],
        "the ordinary raster reference paints the uncovered slot"
    );

    let (inventory, shadowed_seen) = SnapGame::inventory(DEPTHS, plan());
    let (mut rig, mut scene) = shadowed(inventory);
    for frame in 0..3 {
        let image = capture(&mut rig, &mut scene, frame);
        assert_eq!(image, old_image, "capture frame {frame}");
    }
    let old_ordinary = rig.render().unwrap();
    assert_eq!(old_ordinary, old_image, "ordinary frame before resize");

    let resized = [96, 48];
    rig.resize(resized);
    let resized_capture = capture(&mut rig, &mut scene, 3);
    let resized_ordinary = rig.render().unwrap();
    let (inventory, new_seen) = SnapGame::inventory(DEPTHS, plan());
    let mut new_reference = Rig::new(&quad_scene(), resized, |settings| {
        settings.game_passes = inventory;
    });
    let new_image = new_reference.render().unwrap();
    assert_eq!(resized_capture, new_image, "capture frame after resize");
    assert_eq!(resized_ordinary, new_image, "ordinary frame after resize");
    assert_eq!(old_image.len(), (SIZE[0] * SIZE[1]) as usize);
    assert_eq!(new_image.len(), (resized[0] * resized[1]) as usize);
    assert_eq!(
        Rig::pixel_at(&new_image, resized, 3, 20),
        [255, 255, 0, 255]
    );

    assert_resized_coverage(&old_image, &new_image, resized);
    assert_eq!(old_seen.lock().unwrap().recorded, [FRAME_PASS]);
    assert_eq!(new_seen.lock().unwrap().recorded, [FRAME_PASS]);
    assert_eq!(shadowed_seen.lock().unwrap().recorded, [FRAME_PASS; 6]);
}
