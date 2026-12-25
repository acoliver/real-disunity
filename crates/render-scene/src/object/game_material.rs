//! Game-owned material programs for scene-declared vertex formats.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_plan::TextureHandle;
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::{
    ModuleError, StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::ImportTable;

/// Shader modules used by the vertex, G-buffer fragment and optional masked caster stages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameStageSources {
    pub vertex: StageModule,
    pub fragment: StageModule,
    pub masked_caster: Option<StageModule>,
}

impl GameStageSources {
    pub fn new(
        vertex: StageModule,
        fragment: StageModule,
        masked_caster: Option<StageModule>,
    ) -> Self {
        Self {
            vertex,
            fragment,
            masked_caster,
        }
    }

    pub fn from_shared(
        source: &StageSource,
        vertex_entry: &str,
        fragment_entry: &str,
        masked_caster_entry: Option<&str>,
    ) -> Result<Self, ModuleError> {
        let vertex = StageModule {
            source: source.clone(),
            entry_point: vertex_entry.into(),
            kind: StageKind::Vertex,
        };
        let parsed = StageProgram::new(vertex.clone(), StageDeclarations::default())?;
        let fragment = parsed
            .sibling(fragment_entry, StageKind::Fragment)?
            .module()
            .clone();
        let masked_caster = masked_caster_entry
            .map(|entry| {
                parsed
                    .sibling(entry, StageKind::Fragment)
                    .map(|stage| stage.module().clone())
            })
            .transpose()?;
        Ok(Self {
            vertex,
            fragment,
            masked_caster,
        })
    }
}

/// Where a material import is resolved from when the program is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameImportSource {
    /// A texture owned by the resident scene.
    ResidentTexture(TextureHandle),
}

/// Semantic bindings declared for one scene material.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameMaterialImports(BTreeMap<EngineSemantic, GameImportSource>);

impl GameMaterialImports {
    /// Adds a source under `semantic`, replacing and returning an earlier entry.
    pub fn insert(
        &mut self,
        semantic: EngineSemantic,
        source: GameImportSource,
    ) -> Option<GameImportSource> {
        self.0.insert(semantic, source)
    }

    /// Returns the source declared for `semantic`.
    #[must_use]
    pub fn get(&self, semantic: &EngineSemantic) -> Option<GameImportSource> {
        self.0.get(semantic).copied()
    }

    /// Returns each declared pair in semantic order.
    pub fn iter(&self) -> impl Iterator<Item = (&EngineSemantic, &GameImportSource)> {
        self.0.iter()
    }
}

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
    /// Independently declared stage modules.
    pub stages: GameStageSources,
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
    /// Resident imports declared per scene material handle.
    pub imports: BTreeMap<usize, GameMaterialImports>,
}

impl GameMaterialProgram {
    /// A program with `stages` and no material resources, instance data or displacement.
    #[must_use]
    pub fn new(format_id: u16, stages: GameStageSources) -> Self {
        Self {
            format_id,
            stages,
            material_layout: ResourceLayout::default(),
            materials: BTreeMap::new(),
            instance_stride: 0,
            instance_data: Arc::from([]),
            caster_displacement: 0.0,
            skinned: false,
            imports: BTreeMap::new(),
        }
    }

    /// Declares resident imports for one scene material handle.
    #[must_use]
    pub fn with_imports(mut self, material: usize, imports: GameMaterialImports) -> Self {
        self.imports.insert(material, imports);
        self
    }

    /// Every scene material bound by this program.
    pub fn bound_material_indices(&self) -> std::collections::BTreeSet<usize> {
        self.materials
            .keys()
            .chain(self.imports.keys())
            .copied()
            .collect()
    }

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

    fn stage(source: &str, entry: &str, kind: StageKind) -> StageModule {
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.into(),
            kind,
        }
    }

    fn program(format_id: u16, instance_data: &[u8], stride: u32) -> GameMaterialProgram {
        let stages = GameStageSources::new(
            stage("", "vs_game", StageKind::Vertex),
            stage("", "fs_gbuffer", StageKind::Fragment),
            Some(stage("", "fs_caster_masked", StageKind::Fragment)),
        );
        GameMaterialProgram {
            instance_stride: stride,
            instance_data: Arc::from(instance_data),
            ..GameMaterialProgram::new(format_id, stages)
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

    #[test]
    fn shared_module_constructor_rejects_missing_sibling_entry() {
        let source = StageSource::Wgsl(Arc::from(
            "@vertex fn vs_game() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
        ));
        let result = GameStageSources::from_shared(&source, "vs_game", "fs_missing", None);

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("fs_missing"));
    }

    #[test]
    fn materials_bound_only_by_imports_count_as_bound() {
        let mut program = program(0, &[], 0).with_imports(3, GameMaterialImports::default());
        program.materials.insert(1, ImportTable::default());
        assert_eq!(
            program
                .bound_material_indices()
                .into_iter()
                .collect::<Vec<_>>(),
            [1, 3]
        );
    }
}
