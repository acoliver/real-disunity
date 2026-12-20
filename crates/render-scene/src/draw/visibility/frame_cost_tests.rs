//! How often a moving-camera frame refreshes each batch's cached bounds, and that skipping
//! the refreshes a frame does not need changes no fit and no selection.
use std::hash::{Hash, Hasher};

use super::large_scene::{FrameViews, slice_hull, walk, world};
use super::*;
use worldrunner_render_plan::SceneTransform;

fn meshes_of(source: &worldrunner_render_plan::RenderScene) -> Vec<MeshSelection> {
    source
        .geometry()
        .meshes()
        .iter()
        .map(MeshSelection::new)
        .collect()
}

/// One frame as the retained draw runs it: a caster fit per cascade, then the camera and the
/// cascades selected together. Returns the fits and a hash of every view's selection.
/// With `recheck`, every fit and the selection check every batch first, as each did before
/// frames shared one check.
fn frame(
    (instances, meshes): (&Instances, &[MeshSelection]),
    views: &FrameViews,
    recheck: bool,
) -> ([Mat4; 4], u64) {
    let fits = views.receivers.map(|receiver| {
        if recheck {
            instances.recheck_bounds();
        }
        caster_matrix(instances, meshes, None, receiver)
    });
    if recheck {
        instances.recheck_bounds();
    }
    let mut selections: Vec<(Mat4, Selection)> = vec![(views.camera, Selection::default())];
    for (index, &matrix) in fits.iter().enumerate() {
        selections.push((
            matrix,
            Selection {
                casters_only: true,
                slice: Some(slice_hull(views, index, matrix)),
                ..Selection::default()
            },
        ));
    }
    with_placements(
        instances,
        meshes,
        views.eye_millimeters,
        views.fade_eye,
        &parking_lot::RwLock::default(),
        |placements| {
            for (matrix, selection) in &mut selections {
                placements.select_each(&mut [(*matrix, selection)], super::test_hooks::tasks(), 1);
            }
        },
    );
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (_, selection) in &selections {
        for range in &selection.ranges {
            (range.key, range.lod, range.slots.clone()).hash(&mut hasher);
        }
        selection.stats.considered.hash(&mut hasher);
        selection.stats.culled.hash(&mut hasher);
        selection.stats.drawn_per_lod.hash(&mut hasher);
    }
    (fits, hasher.finish())
}

fn assert_same_frames(
    frames: std::ops::Range<u16>,
    memoized: (&Instances, &[MeshSelection]),
    reference: (&Instances, &[MeshSelection]),
) {
    for step in frames {
        let views = walk(step);
        let (fits, selected) = frame(memoized, &views, false);
        let (expected, expected_selected) = frame(reference, &views, true);
        assert_eq!(
            fits.map(|fit| fit.to_cols_array().map(f32::to_bits)),
            expected.map(|fit| fit.to_cols_array().map(f32::to_bits)),
            "frame {step}: cascade fits"
        );
        assert_eq!(selected, expected_selected, "frame {step}: selections");
    }
}

#[test]
fn skipping_unneeded_checks_changes_no_fit_and_no_selection() {
    let source = world(3_000, 20, 9);
    let mut warm = Instances::new(&source);
    let mut cold = Instances::new(&source);
    let mut warm_meshes = meshes_of(&source);
    let mut cold_meshes = meshes_of(&source);
    assert_same_frames(0..8, (&warm, &warm_meshes), (&cold, &cold_meshes));

    // Placements edited between frames, hidden, moved and removed. Each world numbers its
    // handles the same way.
    let handles: Vec<_> = warm.handles().zip(cold.handles()).collect();
    assert_eq!(handles.len(), warm.handles().count());
    for (index, &(handle, twin)) in handles.iter().enumerate().step_by(37) {
        let (object, visible) = warm.get(handle).unwrap();
        let moved = object.with_transform(SceneTransform {
            position_millimeters: [i64::try_from(index).unwrap() * 200 - 50_000, 30_000, 1_000],
            ..*object.transform()
        });
        for (instances, handle) in [(&mut warm, handle), (&mut cold, twin)] {
            instances.set_object(handle, moved).unwrap();
            if index % 3 == 0 {
                instances.set_visible(handle, !visible).unwrap();
            }
        }
    }
    assert_same_frames(8..14, (&warm, &warm_meshes), (&cold, &cold_meshes));
    for &(handle, twin) in handles.iter().step_by(101) {
        warm.remove(handle).unwrap();
        cold.remove(twin).unwrap();
    }
    assert_same_frames(14..18, (&warm, &warm_meshes), (&cold, &cold_meshes));

    // A mesh replaced by another selection, which forgets its batches' bounds.
    for (instances, meshes) in [(&mut warm, &mut warm_meshes), (&mut cold, &mut cold_meshes)] {
        meshes[3] = MeshSelection::new(&source.geometry().meshes()[4]);
        instances.forget_mesh_bounds(3);
    }
    assert_same_frames(18..22, (&warm, &warm_meshes), (&cold, &cold_meshes));
}
