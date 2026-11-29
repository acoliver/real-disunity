//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Sky {
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame: &wgpu::BindGroup) {
        self.draw_targets(pass, frame, self.background);
    }
}
