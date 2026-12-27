//! Registration and updates of game material programs, and the route state a retained edit carries over.
use super::{DrawError, SceneGpu, append};
use crate::object::GameMaterialInputUpdate;
use crate::object::prepared::declared::groups::{GroupGeometry, LevelShape};

impl SceneGpu {
    pub(super) fn validate_mesh_replacement_groups(
        &self,
        mesh: usize,
        replacement: &super::prepared::PreparedMesh,
    ) -> Result<(), DrawError> {
        let Some(programs) = &self.declared_programs else {
            return Ok(());
        };
        let mut geometry = self.group_geometry();
        if geometry.levels.len() <= mesh {
            geometry.levels.resize_with(mesh + 1, Vec::new);
        }
        geometry.levels[mesh] = replacement
            .lods
            .iter()
            .map(|lod| LevelShape {
                format: lod.declared.map(|level| level.id),
                indices: lod.index_count,
            })
            .collect();
        crate::object::prepared::PreparedObjects::validate_mesh_replacement(
            programs, mesh, &geometry,
        )
        .map_err(Into::into)
    }

    #[cfg(test)]
    pub(crate) fn declared_program_counts(&self, format_id: u16) -> Vec<usize> {
        self.objects.declared_program_counts(format_id)
    }

    /// The full-resolution terrain type grid for game programs, when terrain is resident.
    pub fn terrain_type_grid(&self) -> Option<(&wgpu::TextureView, [u32; 2])> {
        self.terrain.as_ref().map(|terrain| {
            let scene = terrain.resources.scene.as_ref();
            (
                &terrain.resources.grid_view,
                [scene.columns(), scene.rows()],
            )
        })
    }

    /// Replaces the route's resident resource store, independent of renderer-generation stores.
    pub fn set_declared_resources(&mut self, resources: crate::compositor::GameResources) {
        self.declared_resources = Some(resources);
    }

    /// Returns the route's resident resource store, if one has been registered.
    pub fn declared_resources(&self) -> Option<&crate::compositor::GameResources> {
        self.declared_resources.as_ref()
    }

    /// Carries declared route state across a retained resource edit without re-registering a
    /// second store for the same resident route.
    pub fn retain_declared_route_from(&mut self, previous: &Self) -> Result<(), DrawError> {
        self.declared_resources
            .clone_from(&previous.declared_resources);
        if let Some(programs) = &previous.declared_programs {
            self.set_game_material_programs(programs)?;
        }
        let slot = previous.deferred_slot();
        self.set_deferred_route_with_slot(previous.declared_route.clone(), slot);
        Ok(())
    }

    /// Takes `programs` as the game material programs the scene's declared-format levels draw
    /// with, one per declared format, replacing any registered before. Shadow casters draw those
    /// levels with them from the next frame; a format without a program draws nothing.
    ///
    /// # Errors
    /// [`DrawError::GameProgram`] for a program of a format the scene does not declare, or whose
    /// vertex locations collide with the engine instance stream, or that imports a texture the
    /// scene does not hold; nothing changes then.
    pub fn set_game_material_programs(
        &mut self,
        programs: &crate::object::GameMaterialPrograms,
    ) -> Result<(), DrawError> {
        let materials = append::placement_material_indices(programs);
        let textures = append::resident_texture_resources(&self.retained.textures);
        if self.instances.declared_materials_have_foliage(&materials) {
            return Err(crate::object::prepared::GameProgramError::EngineFoliage.into());
        }
        self.objects.read_group_geometry(self.group_geometry());
        self.objects
            .set_game_programs(programs, &self.device, &self.census, &textures)?;
        self.instances.set_declared_object_ids(&materials);
        self.instances
            .set_game_displacements(programs.iter().flat_map(|(_, program)| {
                program
                    .bound_material_indices()
                    .into_iter()
                    .map(move |material| (material, program.caster_displacement))
            }));
        self.declared_programs
            .get_or_insert_with(|| programs.clone())
            .clone_from(programs);
        Ok(())
    }

    /// The levels and placed meshes resident now, appends and retained edits included.
    fn group_geometry(&self) -> GroupGeometry {
        let levels = self
            .meshes
            .iter()
            .map(|mesh| {
                mesh.lods
                    .iter()
                    .map(|lod| LevelShape {
                        format: lod.declared.map(|draw| draw.format),
                        indices: lod.index_count,
                    })
                    .collect()
            })
            .collect();
        let placed = self
            .instances
            .batches
            .iter()
            .filter(|(_, batch)| batch.has_instances())
            .map(|(&(_, mesh, _), _)| mesh)
            .collect();
        GroupGeometry {
            levels,
            placed,
            materials: self.retained.material_uniforms.len(),
        }
    }

    /// Applies `updates` to the installed declared program of `format_id`, ahead of the next
    /// dependent draw. Routine data updates never re-register the program or re-upload
    /// instance data. Frame constants sent while a frame source selects the groups are kept for
    /// the registered groups and written when the route drops the source.
    ///
    /// # Errors
    /// [`DrawError::GameProgram`] for a format with no installed program, an unknown
    /// frame-constant block, or a size-mismatched or out-of-range update; nothing is written
    /// then.
    pub fn update_game_material_inputs(
        &mut self,
        format_id: u16,
        updates: &[GameMaterialInputUpdate],
    ) -> Result<(), DrawError> {
        let selects = |update: &GameMaterialInputUpdate| {
            matches!(update, GameMaterialInputUpdate::SelectDraw { .. })
        };
        if updates.iter().any(selects) {
            self.objects.read_group_geometry(self.group_geometry());
        }
        let changed = match &self.declared_programs {
            Some(programs) => self.objects.updated_groups(format_id, updates, programs)?,
            None => Vec::new(),
        };
        self.objects
            .update_game_material_inputs(format_id, updates)?;
        if let Some(programs) = &mut self.declared_programs {
            for group in &changed {
                programs.replace_group(group);
            }
        }
        self.objects.accept_groups(changed);
        Ok(())
    }
}
