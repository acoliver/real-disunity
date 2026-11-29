//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ConfiguredFrameRenderer {
    pub(crate) fn force_material_mip_bias(&self, bias: Option<f32>) {
        self.state.current().force_material_mip_bias(bias);
    }
}
