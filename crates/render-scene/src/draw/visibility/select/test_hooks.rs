//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

pub(crate) fn reset_spatial_tests() {
    for count in &SPATIAL_TESTS {
        count.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

pub(crate) fn spatial_tests() -> [usize; 2] {
    std::array::from_fn(|index| SPATIAL_TESTS[index].load(std::sync::atomic::Ordering::Relaxed))
}

impl Selection {
    pub fn rebuild(
        &mut self,
        instances: &Instances,
        meshes: &[MeshSelection],
        matrix: Mat4,
        eye_millimeters: [i64; 3],
    ) {
        self.rebuild_with_eye(
            instances,
            meshes,
            matrix,
            eye_millimeters,
            crate::geometry::millimeters_to_meters(eye_millimeters),
        );
    }

    pub fn rebuild_with_eye(
        &mut self,
        instances: &Instances,
        meshes: &[MeshSelection],
        matrix: Mat4,
        eye_millimeters: [i64; 3],
        fade_eye: Vec3,
    ) {
        with_placements(
            instances,
            meshes,
            eye_millimeters,
            fade_eye,
            &parking_lot::RwLock::default(),
            |placements| {
                placements.select_each(&mut [(matrix, self)], super::super::test_hooks::tasks(), 1);
            },
        );
    }
}

pub(crate) fn fade_cull_disabled(instances: &Instances) -> bool {
    instances.fade_cull_disabled
}
