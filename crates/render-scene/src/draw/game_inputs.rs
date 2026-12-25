//! Registration of game material programs and the route state a retained edit carries over.
use super::{DrawError, SceneGpu, append};

impl SceneGpu {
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
        let materials = append::declared_material_indices(programs);
        let textures = append::resident_texture_resources(&self.retained.textures);
        if self.instances.declared_materials_have_foliage(&materials) {
            return Err(crate::object::prepared::GameProgramError::EngineFoliage.into());
        }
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
}
