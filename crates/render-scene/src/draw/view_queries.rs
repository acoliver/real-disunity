use super::{SceneGpu, ViewStats, selection_reuse, visibility};

impl SceneGpu {
    /// Owned statistics from the most recently submitted main-camera pass.
    pub fn view_stats(&self) -> ViewStats {
        self.views[selection_reuse::CAMERA]
            .published
            .read()
            .stats
            .clone()
    }

    /// Owned statistics from the most recently submitted shadow cascade zero.
    pub fn shadow_view_stats(&self) -> ViewStats {
        self.cascade_view_stats(0)
    }

    /// Owned statistics for one of the four supported shadow view indices.
    pub fn cascade_view_stats(&self, index: usize) -> ViewStats {
        self.views[index + 1].published.read().stats.clone()
    }

    pub(crate) fn has_transmission(&self) -> bool {
        self.instances.batches.iter().any(|(key, batch)| {
            batch.has_instances()
                && (self.instances.transmission[key.2]
                    || self.mesh_selection[key.1]
                        .material_slots
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|slot| self.instances.transmission[slot.material().raw() as usize]))
        })
    }

    pub(crate) fn has_shadow_receivers(&self) -> bool {
        self.terrain.is_some()
            || self
                .instances
                .batches
                .values()
                .any(crate::instances::batch::InstanceBatch::has_instances)
    }

    /// Relief fragment-depth equivalence must be proved before consuming its metadata winner.
    pub(crate) fn has_relief(&self) -> bool {
        visibility::has_relief(&self.instances, &self.mesh_selection)
    }
}
