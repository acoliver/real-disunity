//! Game-owned material programs for scene-declared vertex formats.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::binding::ResourceLayout;
use worldrunner_render_program::module::StageSource;
use worldrunner_render_program::runtime::ImportTable;

/// A game's shader and material resources for one declared vertex format.
///
/// Declared-level position unpack is lent at engine set 3, binding 0, under the semantic
/// `scene.declared_unpack`. A vertex stage that reads a stored position scale declares a
/// `vec4<f32>` uniform there and multiplies its position by `.xyz`.
///
/// `instance_data` stores one fixed-size record for each scene placement, in scene object order.
/// The vertex stage reads `@location(9) object: vec4<u32>`, indexes with `object.x`, and reads
/// `instance_data[object.x]` from `@group(3) @binding(1) var<storage, read> instance_data: array<Record>`.
/// The renderer uploads the records once with the scene.
#[derive(Clone, Debug)]
pub struct GameMaterialProgram {
    /// The format id declared by the scene's `SceneGeometry`.
    pub format_id: u16,
    /// WGSL or SPIR-V source shared by the stages below.
    pub source: StageSource,
    /// Vertex entry point accepting the declared vertex attributes.
    pub vertex_entry: String,
    /// Fragment entry point used by the G-buffer pass.
    pub fragment_entry: String,
    /// Fragment entry point used by alpha-tested shadow casters.
    pub masked_caster_entry: String,
    /// Material-owned set-1 bindings.
    pub material_layout: ResourceLayout,
    /// Set-1 imports indexed by scene material handle.
    pub materials: BTreeMap<usize, ImportTable>,
    /// Bytes in one instance record, including zero when no game data is needed.
    pub instance_stride: u32,
    /// Instance records in scene object order.
    pub instance_data: Arc<[u8]>,
    /// Maximum world-space caster vertex displacement.
    pub caster_displacement: f32,
    /// Whether the program's geometry uses the scene skin stream.
    pub skinned: bool,
}

impl GameMaterialProgram {
    /// Returns the number of placement records, rejecting malformed byte lengths.
    pub fn instance_count(&self) -> Option<usize> {
        if self.instance_stride == 0 {
            return self.instance_data.is_empty().then_some(0);
        }
        self.instance_data
            .len()
            .checked_div(self.instance_stride as usize)
            .filter(|_| {
                self.instance_data
                    .len()
                    .is_multiple_of(self.instance_stride as usize)
            })
    }
}

/// The registered program for each declared format in a scene.
#[derive(Clone, Debug, Default)]
pub struct GameMaterialPrograms(BTreeMap<u16, GameMaterialProgram>);

impl GameMaterialPrograms {
    /// Registers one program per format id, returning a replaced registration if present.
    pub fn register(&mut self, program: GameMaterialProgram) -> Option<GameMaterialProgram> {
        self.0.insert(program.format_id, program)
    }

    /// Finds the material program for a declared format id.
    pub fn get(&self, format_id: u16) -> Option<&GameMaterialProgram> {
        self.0.get(&format_id)
    }

    /// Returns all registered programs keyed by their declared format id.
    pub fn iter(&self) -> impl Iterator<Item = (&u16, &GameMaterialProgram)> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(format_id: u16, instance_data: &[u8], stride: u32) -> GameMaterialProgram {
        GameMaterialProgram {
            format_id,
            source: StageSource::Wgsl(Arc::from("")),
            vertex_entry: "vs_game".into(),
            fragment_entry: "fs_gbuffer".into(),
            masked_caster_entry: "fs_caster_masked".into(),
            material_layout: ResourceLayout::default(),
            materials: BTreeMap::new(),
            instance_stride: stride,
            instance_data: Arc::from(instance_data),
            caster_displacement: 0.0,
            skinned: false,
        }
    }

    #[test]
    fn format_ids_select_programs_and_re_registration_replaces_the_entry() {
        let mut programs = GameMaterialPrograms::default();
        assert!(programs.register(program(4, &[], 0)).is_none());
        assert!(programs.register(program(9, &[], 0)).is_none());
        let replaced = programs.register(program(4, &[1, 2, 3, 4], 4)).unwrap();
        assert_eq!(replaced.instance_count(), Some(0));
        assert_eq!(programs.get(4).unwrap().instance_count(), Some(1));
        assert_eq!(programs.get(9).unwrap().format_id, 9);
        assert!(programs.get(2).is_none());
    }

    #[test]
    fn instance_count_rejects_partial_records_and_zero_stride_data() {
        assert_eq!(program(1, &[0; 7], 4).instance_count(), None);
        assert_eq!(program(1, &[0; 1], 0).instance_count(), None);
        assert_eq!(program(1, &[], 0).instance_count(), Some(0));
    }
}
