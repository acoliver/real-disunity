use super::{SceneMaterial, SceneResources, SceneTexture, SceneValidationError, TextureHandle};
use std::sync::Arc;

impl SceneResources {
    /// Adds textures and materials after the existing ones and validates only the new entries
    /// against the combined tables. On error the tables are as they were.
    ///
    /// The tables are shared copy-on-write: appending to a value whose tables another value
    /// still shares copies the existing entries once.
    pub(in crate::scene) fn append(
        &mut self,
        textures: Vec<SceneTexture>,
        materials: Vec<SceneMaterial>,
    ) -> Result<(), SceneValidationError> {
        if textures.is_empty() && materials.is_empty() {
            return Ok(());
        }
        let (first_texture, first_material) = (self.textures.len(), self.materials.len());
        for (part, count) in [
            ("texture table", first_texture + textures.len()),
            ("material table", first_material + materials.len()),
        ] {
            if u32::try_from(count).is_err() {
                return Err(SceneValidationError::ArithmeticOverflow { part });
            }
        }
        Arc::make_mut(&mut self.textures).extend(textures);
        Arc::make_mut(&mut self.materials).extend(materials);
        let result = self
            .validate_entries(first_texture, first_material)
            .and_then(|()| self.total_with(&self.textures[first_texture..]));
        match result {
            Ok(total) => {
                self.logical_bytes = total;
                Ok(())
            }
            Err(error) => {
                Arc::make_mut(&mut self.textures).truncate(first_texture);
                Arc::make_mut(&mut self.materials).truncate(first_material);
                Err(error)
            }
        }
    }

    /// Validates the entries from the given positions on, naming the first one that fails.
    fn validate_entries(
        &self,
        first_texture: usize,
        first_material: usize,
    ) -> Result<(), SceneValidationError> {
        let named = |table, index, source| SceneValidationError::AppendedEntry {
            table,
            index,
            source: Box::new(source),
        };
        for (offset, texture) in self.textures[first_texture..].iter().enumerate() {
            texture
                .validate()
                .map_err(|error| named("texture", first_texture + offset, error))?;
        }
        for (offset, material) in self.materials[first_material..].iter().enumerate() {
            self.validate_material(material)
                .map_err(|error| named("material", first_material + offset, error))?;
        }
        Ok(())
    }

    /// Exchanges each named texture with the one in the table and revalidates the materials once,
    /// so that `textures` holds the old ones and a second call undoes the first. On error both
    /// are as they were. The caller has checked that the handles are distinct and in range.
    pub(in crate::scene) fn replace_textures(
        &mut self,
        textures: &mut [(TextureHandle, SceneTexture)],
    ) -> Result<(), SceneValidationError> {
        if textures.is_empty() {
            return Ok(());
        }
        for (_, texture) in textures.iter() {
            texture.validate()?;
        }
        let total = self.total_replacing(textures)?;
        self.swap_textures(textures);
        if let Err(error) = self.validate_from(self.textures.len(), 0) {
            self.swap_textures(textures);
            return Err(error);
        }
        self.logical_bytes = total;
        Ok(())
    }

    fn swap_textures(&mut self, textures: &mut [(TextureHandle, SceneTexture)]) {
        let table = Arc::make_mut(&mut self.textures);
        for (handle, texture) in textures {
            let index = usize::try_from(handle.raw()).expect("u32 table index fits usize");
            std::mem::swap(&mut table[index], texture);
        }
    }
}
