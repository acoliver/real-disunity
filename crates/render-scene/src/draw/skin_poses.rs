//! Pose updates of a resident scene: each pose's palettes are rewritten in its own range of the
//! scene palette, so the palette buffer, the ranges every placement's descriptor names and every
//! bind group that lends the palette stay as they are.
use super::SceneGpu;
use worldrunner_render_plan::{SceneSkinPose, SkinPoseHandle};

impl SceneGpu {
    /// Takes each `(handle, pose)` as the new palettes of that pose: the scene palette's bytes
    /// for the next submitted frame, and the reach that bounds the pose's placements.
    ///
    /// The poses come from the scene the host validated (`SceneGeometry::set_skin_pose`): each
    /// handle names a resident pose and keeps its joint count.
    ///
    /// # Panics
    ///
    /// When a pose has another joint count than its range.
    pub fn write_skin_poses(&mut self, poses: &[(SkinPoseHandle, &SceneSkinPose)]) {
        for &(handle, pose) in poses {
            let range = self.instances.set_skin_pose(handle, pose);
            let (offset, bytes) = crate::skinning::ScenePalette::write_of(range, pose);
            self.objects.write_palette(offset, &bytes);
        }
    }
}
