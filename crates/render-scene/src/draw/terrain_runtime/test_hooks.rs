//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SceneGpu {
    /// How many prepared pipelines and sets the terrain keeps.
    pub(crate) fn kept_terrain(&self) -> (usize, usize) {
        self.terrain
            .as_ref()
            .map_or((0, 0), |terrain| terrain.prepared.kept())
    }
}
