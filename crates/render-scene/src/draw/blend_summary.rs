use worldrunner_render_plan::{SceneAlphaMode, SceneMaterial, SceneObject};

use super::SceneGpu;
use super::visibility::MeshSelection;
use crate::instances::Instances;
use crate::object::prepared::PreparedObjects;

#[derive(Debug, Default, Clone, Copy)]
struct Drawn {
    blend: usize,
    depth_write: usize,
    no_shadow: usize,
}

/// Counts material references through all possible LODs of resident placements. As with pair
/// preparation, visibility and current LOD do not change which pipelines a scene can use.
#[derive(Debug, Default)]
pub(super) struct BlendSummary {
    resident: usize,
    drawn: Drawn,
    /// How many times the counts were taken over every placement.
    #[cfg(test)]
    pub(super) recounts: usize,
}

impl BlendSummary {
    pub(super) fn extend(&mut self, materials: &[SceneMaterial]) {
        self.resident += materials
            .iter()
            .filter(|material| matches!(material.alpha_mode(), SceneAlphaMode::Blend(_)))
            .count();
    }

    fn contribution(
        &self,
        meshes: &[MeshSelection],
        objects: &PreparedObjects,
        mesh: usize,
        material: usize,
    ) -> Drawn {
        let mut drawn = Drawn::default();
        if self.resident == 0 {
            return drawn;
        }
        for index in meshes[mesh].lod_materials(material) {
            if let Some(blend) = objects.blend(index) {
                drawn.blend += 1;
                drawn.depth_write += usize::from(blend.depth_write);
                drawn.no_shadow += usize::from(!blend.cast_shadows);
            }
        }
        drawn
    }

    pub(super) fn recompute(
        &mut self,
        instances: &Instances,
        meshes: &[MeshSelection],
        objects: &PreparedObjects,
    ) {
        #[cfg(test)]
        {
            self.recounts += 1;
        }
        self.drawn = Drawn::default();
        if self.resident == 0 {
            return;
        }
        for (&(_, mesh, material), batch) in &instances.batches {
            if batch.has_instances() {
                let count = batch.occupied();
                let drawn = self.contribution(meshes, objects, mesh, material);
                self.drawn.blend += drawn.blend * count;
                self.drawn.depth_write += drawn.depth_write * count;
                self.drawn.no_shadow += drawn.no_shadow * count;
            }
        }
    }

    pub(super) fn depth_write(&self) -> Option<bool> {
        (self.drawn.blend > 0).then_some(self.drawn.depth_write > 0)
    }

    pub(super) fn filters_casters(&self) -> bool {
        self.drawn.no_shadow > 0
    }
}

impl SceneGpu {
    pub(super) fn adjust_blend_placement(&mut self, object: SceneObject, added: bool) {
        let counts = self.blend_summary.contribution(
            &self.mesh_selection,
            &self.objects,
            object.mesh().raw() as usize,
            object.material().raw() as usize,
        );
        let drawn = &mut self.blend_summary.drawn;
        if added {
            drawn.blend += counts.blend;
            drawn.depth_write += counts.depth_write;
            drawn.no_shadow += counts.no_shadow;
        } else {
            drawn.blend -= counts.blend;
            drawn.depth_write -= counts.depth_write;
            drawn.no_shadow -= counts.no_shadow;
        }
    }

    pub(super) fn refresh_blend_summary(&mut self) {
        self.blend_summary
            .recompute(&self.instances, &self.mesh_selection, &self.objects);
    }
}
