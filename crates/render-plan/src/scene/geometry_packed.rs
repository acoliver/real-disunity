#[cfg(test)]
use super::BillboardPolicy;
use super::SceneMeshLod;
use super::SceneValidationError;
use crate::scene::skinning::SkeletonHandle;

impl SceneMeshLod {
    /// Declares packed skinning metadata; influence lanes remain in the packed vertex bytes.
    pub fn with_skin_declaration(
        mut self,
        skeleton: SkeletonHandle,
        joint_count: usize,
    ) -> Result<Self, SceneValidationError> {
        crate::scene::skinning::refuse_facing_billboard(self.billboard)?;
        self.skeleton = Some(skeleton);
        self.declared_joint_count = Some(joint_count);
        Ok(self)
    }

    /// Number of joints used by a declared packed skinned level.
    #[must_use]
    pub const fn declared_joint_count(&self) -> Option<usize> {
        self.declared_joint_count
    }
}

#[cfg(test)]
#[path = "geometry_packed_tests.rs"]
mod tests;
