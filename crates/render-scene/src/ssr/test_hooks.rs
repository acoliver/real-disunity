//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Ssr {
    pub fn new(
        device: &wgpu::Device,
        config: FrameConfig,
        settings: SceneSsr,
        screen: &mut SceneMetadata,
    ) -> Result<Self, FrameError> {
        Self::with_velocity(device, config, settings, screen, false)
    }
}
