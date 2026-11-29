//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SceneGpu {
    /// `caster_matrices` for one receiver.
    pub(crate) fn caster_matrix(&self, receiver: glam::Mat4) -> glam::Mat4 {
        let mut fit = [receiver];
        self.caster_matrices(&mut fit);
        fit[0]
    }
}
