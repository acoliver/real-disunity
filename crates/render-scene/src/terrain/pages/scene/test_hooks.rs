//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ScenePages {
    pub fn new(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        source: TerrainPageSource,
        bounds: [f32; 4],
    ) -> Result<Self, ConfigurationError<DriverAllocationError>> {
        Self::with_layered(device, authority, source, bounds, None)
    }
}
