//! How a [`ScenePipelines`] reaches its terrain: the programs of its context on the runtime.

use super::ScenePipelines;
#[cfg(test)]
mod test_hooks;

impl ScenePipelines {
    /// Whether the device these pipelines were built for holds the layered terrain sources.
    pub(crate) fn layered_terrain_supported(&self) -> bool {
        crate::terrain::pages::layered_gpu::supported(&self.terrain_context.device().limits())
    }

    /// The terrain programs of this context.
    pub(crate) fn terrain_context(&self) -> &crate::terrain::program::Context {
        &self.terrain_context
    }
}

impl ScenePipelines {
    /// The object programs of this context.
    pub(crate) fn object_context(&self) -> &crate::object::program::Context {
        &self.object_context
    }
}
