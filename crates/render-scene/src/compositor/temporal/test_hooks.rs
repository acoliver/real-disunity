//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl FrameRenderer {
    pub(crate) fn force_material_mip_bias(&self, bias: Option<f32>) {
        self.temporal.write().mip_bias_override = bias;
    }

    pub(crate) fn force_no_camera_term(&self, disabled: bool) {
        self.temporal.write().camera_term_disabled = disabled;
    }
}
