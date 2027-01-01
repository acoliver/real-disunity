//! Game-owned material programs for scene-declared vertex formats.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use glam::Vec3;

use super::prepared::GameProgramError;
use worldrunner_render_plan::TextureHandle;
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::{
    ModuleError, StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::ImportTable;

/// Instance-stepped vertex attributes supplied alongside a declared mesh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InstanceStreams {
    /// Only the engine's instance attributes accompany the declared vertex stream.
    #[default]
    Engine,
    /// Only the declared vertex stream accompanies each group instance.
    VertexOnly,
    /// Engine attributes and one game-defined instance record stream.
    EngineAndRecords(RecordStream),
    /// Only one game-defined instance record stream accompanies the declared vertices.
    Records(RecordStream),
}

impl InstanceStreams {
    /// Whether only instance groups draw with these streams, so that no scene placement can.
    pub(crate) fn groups_only(&self) -> bool {
        matches!(self, Self::VertexOnly | Self::Records(_))
    }
}

/// One game-defined instance vertex buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordStream {
    /// Bytes between consecutive records.
    pub stride: u32,
    /// Fields in the record.
    pub fields: Vec<RecordField>,
}

/// One attribute within a game-defined instance record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordField {
    /// Name used in validation errors.
    pub name: String,
    /// Shader input location.
    pub location: u32,
    /// Byte offset within each record.
    pub offset: u64,
    /// Vertex fetch format.
    pub format: wgpu::VertexFormat,
}

/// Where a material import is resolved from when the program is installed.
///
/// Resident handles name the scene's own tables, so installation resolves them against the
/// resident scene and no caller owns a copy of the resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameImportSource {
    /// A texture of the resident scene's texture table.
    ResidentTexture(TextureHandle),
    /// The resident scene's whole skin palette storage buffer. Each instance's skin
    /// descriptor supplies its first joint entry, multiplied by three for vec4 rows.
    ResidentSkinPalette,
    /// A frame-constant block declared by the same program.
    FrameConstants(u32),
}

/// One per-frame constant block a declared program reads.
///
/// `index` is the block the update API names; `bytes` is its declared size, which every
/// update of the block must match exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameConstantBlock {
    /// The block's name in updates.
    pub index: u32,
    /// The block's declared byte size.
    pub bytes: u32,
}

/// One validated, staged change to a declared program's mutable inputs.
///
/// A batch applies atomically: every member is checked before any byte is written, so a
/// refused batch leaves every backing exactly as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameMaterialInputUpdate {
    /// The full bytes of one frame-constant block, matching its declared size.
    FrameConstants {
        /// The block's declared index.
        block: u32,
        /// The block's new bytes, exactly its declared size.
        bytes: Arc<[u8]>,
    },
    /// A whole range of consecutive instance records, `count` records from `first`.
    ///
    /// The bytes must be exactly `count` times the program's instance stride; the range must
    /// fit the installed backing.
    InstanceRecords {
        /// The first record in the range.
        first: u32,
        /// How many consecutive records the update rewrites.
        count: u32,
        /// The new bytes of the range, in record order.
        bytes: Arc<[u8]>,
    },
    /// All records of one registered instance group.
    GroupRecords {
        /// The registered group.
        group: GroupId,
        /// The new records, exactly as many bytes as the group was registered with.
        bytes: Arc<[u8]>,
    },
    /// Another draw for one registered instance group.
    SelectDraw {
        /// The registered group.
        group: GroupId,
        /// The material, mesh level and index range to draw from the next frame.
        draw: GroupDraw,
    },
}

/// Semantic bindings of one declared material, keyed by engine semantic.
///
/// Each entry names a resident handle the engine resolves at installation, so the game
/// declares which semantic reads which resident resource and keeps no GPU handle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameMaterialImports(BTreeMap<EngineSemantic, GameImportSource>);

impl GameMaterialImports {
    /// Adds `source` under `semantic`, replacing and returning an earlier entry.
    pub fn insert(
        &mut self,
        semantic: EngineSemantic,
        source: GameImportSource,
    ) -> Option<GameImportSource> {
        self.0.insert(semantic, source)
    }

    /// The source declared for `semantic`, when one is declared.
    #[must_use]
    pub fn get(&self, semantic: &EngineSemantic) -> Option<GameImportSource> {
        self.0.get(semantic).copied()
    }

    /// Each declared `(semantic, source)` pair, in semantic order.
    pub fn iter(&self) -> impl Iterator<Item = (&EngineSemantic, &GameImportSource)> {
        self.0.iter()
    }
}

/// Which faces a declared material program culls in the G-buffer pass.
///
/// Shadow casters always follow the scene material's `double_sided` setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameCullMode {
    /// Use the scene material's `double_sided` setting.
    #[default]
    Material,
    /// Draw both front and back faces.
    None,
    /// Cull front faces.
    Front,
    /// Cull back faces.
    Back,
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
    /// The independently registered program choice for this format.
    pub choice: u16,
    /// Independently declared stage modules used by this material program.
    pub stages: GameStageSources,
    /// Cull mode in the G-buffer pass. Shadow casters do not use it.
    pub gbuffer_cull: GameCullMode,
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
    /// Stage modules selected for explicit scene material slots.
    pub slot_variants: BTreeMap<usize, GameStageSources>,
    /// Resident imports declared per scene material handle, resolved at installation.
    pub imports: BTreeMap<usize, GameMaterialImports>,
    /// The per-frame constant blocks the program declares, by update name.
    pub frame_constants: Vec<FrameConstantBlock>,
    /// Vertex-stepped instance streams shared by every material slot.
    pub streams: InstanceStreams,
    /// Vertex fields read by this choice. `None` uses the scene format's fields.
    pub vertex_attributes: Option<Vec<worldrunner_render_plan::DeclaredAttribute>>,
}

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

impl GameMaterialProgram {
    /// A program with `stages`, the engine instance stream, and no material resources, instance
    /// data or displacement.
    #[must_use]
    pub fn new(format_id: u16, stages: GameStageSources) -> Self {
        Self {
            format_id,
            choice: 0,
            stages,
            gbuffer_cull: GameCullMode::Material,
            material_layout: ResourceLayout::default(),
            materials: BTreeMap::new(),
            instance_stride: 0,
            instance_data: Arc::from([]),
            caster_displacement: 0.0,
            skinned: false,
            slot_variants: BTreeMap::new(),
            imports: BTreeMap::new(),
            frame_constants: Vec::new(),
            streams: InstanceStreams::Engine,
            vertex_attributes: None,
        }
    }

    /// Selects a program choice while retaining the declared vertex format.
    #[must_use]
    pub fn with_choice(mut self, choice: u16) -> Self {
        self.choice = choice;
        self
    }

    /// Overrides the format's vertex view for this choice.
    #[must_use]
    pub fn with_vertex_attributes(
        mut self,
        attributes: Vec<worldrunner_render_plan::DeclaredAttribute>,
    ) -> Self {
        self.vertex_attributes = Some(attributes);
        self
    }

    /// Sets the cull mode of the G-buffer pass. Shadow casters do not use it.
    #[must_use]
    pub fn with_gbuffer_cull(mut self, gbuffer_cull: GameCullMode) -> Self {
        self.gbuffer_cull = gbuffer_cull;
        self
    }

    /// Registers a stage variant for one scene material slot.
    #[must_use]
    pub fn with_slot_variant(mut self, material: usize, stages: GameStageSources) -> Self {
        self.slot_variants.insert(material, stages);
        self
    }

    /// Declares the resident imports of one scene material handle.
    #[must_use]
    pub fn with_imports(mut self, material: usize, imports: GameMaterialImports) -> Self {
        self.imports.insert(material, imports);
        self
    }

    /// Resolves an explicit slot variant or the program's default stages.
    pub fn variant_for(&self, material: usize) -> &GameStageSources {
        self.slot_variants.get(&material).unwrap_or(&self.stages)
    }

    /// Every scene material bound by this program, regardless of import representation.
    pub fn bound_material_indices(&self) -> std::collections::BTreeSet<usize> {
        self.materials
            .keys()
            .chain(self.imports.keys())
            .copied()
            .collect()
    }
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

/// Stable identity of a registered instance group.
pub type GroupId = u64;

/// One instance group drawn with a program of a declared vertex format.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceGroup {
    /// Stable identity within one registration.
    pub id: GroupId,
    /// Registered declared vertex format whose program draws this group.
    pub format: u16,
    /// Registered program choice within `format`.
    pub choice: u16,
    /// World-space minimum and maximum corners of the group's bounds.
    pub bounds: [Vec3; 2],
    /// Number of records or uniform-backed instances to draw.
    pub count: u32,
    /// Per-instance data supplied to the group draw.
    pub data: GroupData,
    /// Material, mesh level and index range drawn by this group.
    pub draw: GroupDraw,
}

/// Data source for one registered group.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupData {
    /// Packed instance records using the program's declared record stream.
    Records(Arc<[u8]>),
    /// A per-draw uniform prefix. The engine zero-fills its reflected block tail.
    Uniform {
        /// Semantic used by the program's reflected resource binding.
        semantic: EngineSemantic,
        /// Immutable bytes copied to the start of the full reflected block.
        prefix: Arc<[u8]>,
    },
}

/// The declared mesh level and material range drawn for an instance group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupDraw {
    /// Scene material index used by the declared program.
    pub material: usize,
    /// Scene mesh index containing the declared level.
    pub mesh: usize,
    /// Level index within `mesh`.
    pub level: usize,
    /// Index range relative to the selected level.
    pub indices: Range<u32>,
    /// Front-face orientation and cull behavior for this group.
    pub winding: Winding,
}

/// Front-face orientation used for one declared group draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Winding {
    /// The mesh uses the program's ordinary front-face orientation.
    #[default]
    Ordinary,
    /// The mesh's front face is reversed by a reflected transform.
    Mirrored,
    /// Both faces are accepted.
    TwoSided,
}

/// The registered program for each declared format in a scene.
#[derive(Clone, Debug, Default)]
pub struct GameMaterialPrograms {
    programs: BTreeMap<(u16, u16), GameMaterialProgram>,
    groups: Vec<InstanceGroup>,
}

impl GameMaterialPrograms {
    /// Registers one program per format and choice, returning a replaced registration if present.
    pub fn register(&mut self, program: GameMaterialProgram) -> Option<GameMaterialProgram> {
        self.programs
            .insert((program.format_id, program.choice), program)
    }

    /// Finds the default material program for a declared format id.
    pub fn get(&self, format_id: u16) -> Option<&GameMaterialProgram> {
        self.get_choice(format_id, 0)
    }

    /// Finds one program choice for a declared format id.
    pub fn get_choice(&self, format_id: u16, choice: u16) -> Option<&GameMaterialProgram> {
        self.programs.get(&(format_id, choice))
    }

    /// Returns all registered programs keyed by format and choice.
    pub fn iter(&self) -> impl Iterator<Item = (&(u16, u16), &GameMaterialProgram)> {
        self.programs.iter()
    }

    /// Registers a group. Register its format program first.
    pub fn register_group(&mut self, group: InstanceGroup) -> Result<(), GameProgramError> {
        if !self.programs.contains_key(&(group.format, group.choice)) {
            return Err(GameProgramError::GroupWithoutChoice {
                group: group.id,
                format: group.format,
                choice: group.choice,
            });
        }
        if self.groups.iter().any(|existing| existing.id == group.id) {
            return Err(GameProgramError::DuplicateGroup(group.id));
        }
        self.groups.push(group);
        Ok(())
    }

    /// Registered groups in registration order.
    pub fn groups(&self) -> &[InstanceGroup] {
        &self.groups
    }

    pub(crate) fn replace_group(&mut self, group: &InstanceGroup) {
        if let Some(held) = self.groups.iter_mut().find(|held| held.id == group.id) {
            held.clone_from(group);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(format_id: u16, instance_data: &[u8], stride: u32) -> GameMaterialProgram {
        GameMaterialProgram {
            format_id,
            choice: 0,
            stages: GameStageSources::new(
                StageModule {
                    source: StageSource::Wgsl(Arc::from("")),
                    entry_point: "vs_game".into(),
                    kind: StageKind::Vertex,
                },
                StageModule {
                    source: StageSource::Wgsl(Arc::from("")),
                    entry_point: "fs_gbuffer".into(),
                    kind: StageKind::Fragment,
                },
                Some(StageModule {
                    source: StageSource::Wgsl(Arc::from("")),
                    entry_point: "fs_caster_masked".into(),
                    kind: StageKind::Fragment,
                }),
            ),
            gbuffer_cull: GameCullMode::Material,
            material_layout: ResourceLayout::default(),
            materials: BTreeMap::new(),
            instance_stride: stride,
            instance_data: Arc::from(instance_data),
            caster_displacement: 0.0,
            skinned: false,
            slot_variants: BTreeMap::new(),
            imports: BTreeMap::new(),
            frame_constants: Vec::new(),
            streams: InstanceStreams::Engine,
            vertex_attributes: None,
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
    fn separate_stage_sources_register_a_fragment_from_another_module() {
        let vertex = StageModule {
            source: StageSource::Wgsl(Arc::from(
                "@vertex fn vs_game() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
            )),
            entry_point: "vs_game".into(),
            kind: StageKind::Vertex,
        };
        let fragment = StageModule {
            source: StageSource::Wgsl(Arc::from(
                "@fragment fn fs_gbuffer() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }",
            )),
            entry_point: "fs_gbuffer".into(),
            kind: StageKind::Fragment,
        };
        let stages = GameStageSources::new(vertex.clone(), fragment.clone(), None);
        let mut programs = GameMaterialPrograms::default();
        programs.register(GameMaterialProgram::new(6, stages));

        let registered = programs.get(6).unwrap();
        assert_eq!(registered.stages.vertex, vertex);
        assert_eq!(registered.stages.fragment, fragment);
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
    fn material_slots_resolve_their_registered_stage_variants() {
        let base = program(8, &[], 0);
        let alternate = GameStageSources::new(
            base.stages.vertex.clone(),
            StageModule {
                source: StageSource::Wgsl(Arc::from(
                    "@fragment fn fs_alt() -> @location(0) vec4<f32> { return vec4<f32>(0.0); }",
                )),
                entry_point: "fs_alt".into(),
                kind: StageKind::Fragment,
            },
            None,
        );
        let registered = base.with_slot_variant(3, alternate.clone());

        assert_eq!(registered.variant_for(3), &alternate);
        assert_eq!(registered.variant_for(4), &registered.stages);
    }

    #[test]
    fn groups_require_a_registered_program_and_unique_ids() {
        let group = |id| InstanceGroup {
            id,
            format: 1,
            choice: 0,
            bounds: [Vec3::ZERO, Vec3::ONE],
            count: 0,
            data: GroupData::Records(Arc::from([])),
            draw: GroupDraw {
                material: 0,
                mesh: 0,
                level: 0,
                indices: 0..1,
                winding: Winding::Ordinary,
            },
        };
        let mut programs = GameMaterialPrograms::default();
        assert_eq!(
            programs.register_group(group(4)),
            Err(GameProgramError::GroupWithoutChoice {
                group: 4,
                format: 1,
                choice: 0
            })
        );
        programs.register(program(1, &[], 0));
        assert!(programs.register_group(group(4)).is_ok());
        assert_eq!(
            programs.register_group(group(4)),
            Err(GameProgramError::DuplicateGroup(4))
        );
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
