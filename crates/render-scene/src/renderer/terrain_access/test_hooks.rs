//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ScenePipelines {
    /// What the program runtime that records terrain has built.
    pub(crate) fn terrain_runtime_stats(
        &self,
    ) -> worldrunner_render_program::runtime::RuntimeStats {
        self.terrain_context.family().stats()
    }

    /// What the program runtime that records objects has built. It is apart from the terrain's:
    /// both are made once for a family of pipelines.
    pub(crate) fn object_runtime_stats(&self) -> worldrunner_render_program::runtime::RuntimeStats {
        self.object_context.family().object_stats()
    }
}
