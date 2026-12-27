/// Why the bytes given for a frame-constant block are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConstantsFault {
    /// The program declares no block of this index.
    #[error("the program does not declare this block")]
    Undeclared,
    /// A group draws with the choice, and the frame gives no bytes for the block.
    #[error("a selected group needs this block, but no bytes are given")]
    Missing,
    /// The bytes do not have the declared size.
    #[error("{got} bytes are given, but the block declares {declared}")]
    Size { declared: u32, got: usize },
    /// The block cannot be copied into its buffer.
    #[error("its size of {got} bytes is not a multiple of 4")]
    Unaligned { got: usize },
}

/// A game program the scene cannot draw with.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GameProgramError {
    /// The scene declares no vertex format of this id.
    #[error(
        "game material program for declared vertex format {0}, which the scene does not declare"
    )]
    UnknownFormat(u16),
    /// A declared shader input has no compatible vertex attribute supplier.
    #[error(
        "declared vertex format {format}, material slot {}, entry point {entry_point}, field {field}: {reason}",
        slot_label(.slot.as_ref())
    )]
    VertexInput {
        format: u16,
        slot: Option<usize>,
        entry_point: String,
        field: String,
        reason: String,
    },
    /// A declared vertex or instance stream violates its input layout contract.
    #[error(
        "declared vertex format {format}, material slot {}, entry point {entry_point}, field {field}: {reason}",
        slot_label(.slot.as_ref())
    )]
    StreamLayout {
        format: u16,
        slot: Option<usize>,
        entry_point: String,
        field: String,
        reason: String,
    },
    /// A group names a format and choice with no registered program.
    #[error("instance group {group} names unknown program choice {choice} for format {format}")]
    GroupWithoutChoice {
        group: u64,
        format: u16,
        choice: u16,
    },
    /// Group ids are unique within a registration.
    #[error("instance group id {0} is registered more than once")]
    DuplicateGroup(u64),
    /// An update names a group that is not registered.
    #[error("instance group {group} is not registered")]
    UnknownGroup { group: u64 },
    /// An update for one format names a group of another.
    #[error("instance group {group} has format {registered}, not {format}")]
    GroupFormat {
        group: u64,
        registered: u16,
        format: u16,
    },
    /// Group records and draw selection are owned by the active frame source.
    #[error("instance group {group} cannot be updated while a frame source owns the selected list")]
    SourcedGroupUpdate { group: u64 },
    /// A group program must consume records rather than engine instance data.
    #[error("instance group format {format} does not use a records stream")]
    GroupProgramStreams { format: u16 },
    /// Records need a records stream and a uniform prefix needs a vertex-only program.
    #[error("instance group {group} supplies data that the streams of its program do not read")]
    GroupDataStreams { group: u64 },
    /// A uniform group prefix exceeds its reflected block or declared minimum size.
    #[error(
        "instance group {group} has a uniform prefix of {prefix} bytes, longer than its block of {block}"
    )]
    UniformPrefixTooLong {
        group: u64,
        prefix: usize,
        block: usize,
    },
    /// Uniform prefixes must contain complete four-byte values.
    #[error("instance group {group} has a uniform prefix of {prefix} bytes, not a multiple of 4")]
    UniformPrefixUnaligned { group: u64, prefix: usize },
    /// A uniform group semantic must be present in the selected material import table.
    #[error("instance group {group} names uniform {semantic}, which its program does not bind")]
    UnknownUniformSemantic { group: u64, semantic: String },
    /// The group material is absent from the scene.
    #[error("instance group {group} references absent material {material}")]
    GroupMaterial { group: u64, material: usize },
    /// A group program declares set 1 without imports for its material.
    #[error("instance group {group} has no set-1 import table for material {material}")]
    GroupMaterialImports { group: u64, material: usize },
    /// The group mesh is absent from the scene.
    #[error("instance group {group} references absent mesh {mesh}")]
    GroupMesh { group: u64, mesh: usize },
    /// The group level is absent from its mesh.
    #[error("instance group {group} references absent level {level} on mesh {mesh}")]
    GroupLevel {
        group: u64,
        mesh: usize,
        level: usize,
    },
    /// The group's target level uses a different declared format.
    #[error("instance group {group} level does not use format {format}")]
    GroupLevelFormat { group: u64, format: u16 },
    /// The group's index range is empty, reversed or out of range.
    #[error("instance group {group} has invalid indices {start}..{end}")]
    GroupIndices { group: u64, start: u32, end: u32 },
    /// The group's record byte length does not match its count and stride.
    #[error("instance group {group} has {actual} record bytes, expected {expected}")]
    GroupRecordLength {
        group: u64,
        expected: usize,
        actual: usize,
    },
    /// The group's count and record stride overflow the host address space.
    #[error("instance group {group} record byte count overflows")]
    GroupRecordSizeOverflow { group: u64 },
    /// The group's world bounds are inverted or non-finite.
    #[error("instance group {group} has invalid bounds")]
    GroupBounds { group: u64 },
    /// A set-three group needs a resident unpack range for its selected level.
    #[error("instance group {group} has no set-three unpack range for its selected level")]
    GroupUnpackMissing { group: u64 },
    /// A scene placement cannot use a records-only format.
    #[error("format {format} has an ordinary placement on mesh {mesh}")]
    RecordsPlacement { format: u16, mesh: usize },
    /// A program that reads the engine instance stream binds a material with foliage placements,
    /// whose wind values the program's object ids would replace.
    #[error("declared game material programs cannot be registered for a scene with engine foliage")]
    EngineFoliage,
    /// A declared import names a texture the resident scene does not hold.
    #[error(
        "declared import {semantic} names resident texture {texture}, beyond the resident texture table"
    )]
    UnknownResidentTexture { semantic: String, texture: u32 },
    /// A declared palette import has no resident scene palette.
    #[error("declared skin palette import {semantic} requires a scene with skin poses")]
    MissingResidentSkinPalette { semantic: String },
    /// A declared frame constant index must identify exactly one block.
    #[error("declared vertex format {format} repeats frame constant block {block}")]
    DuplicateFrameConstantBlock { format: u16, block: u32 },
    /// An update names a format with no installed program.
    #[error("game material input update names declared format {0}, which has no installed program")]
    NoProgram(u16),
    /// An update names instance records for a program without an instance-data stream.
    #[error(
        "game material input update names declared format {0}, whose program has no instance data"
    )]
    NoInstanceData(u16),
    /// An update names a frame-constant block the installed program does not declare.
    #[error(
        "game material input update names frame constant block {block} of declared format {format}, which the installed program does not declare"
    )]
    UnknownFrameConstantBlock { format: u16, block: u32 },
    /// An update's bytes do not match the declared size of the block they name.
    #[error(
        "game material input update for frame constant block {block} of declared format {format} carries {got} bytes, but the block declares {declared}"
    )]
    FrameConstantSize {
        format: u16,
        block: u32,
        declared: u32,
        got: usize,
    },
    /// An update's block cannot be copied into its buffer.
    #[error(
        "game material input update for frame constant block {block} of declared format {format} carries {got} bytes, which is not a multiple of 4"
    )]
    FrameConstantAlignment { format: u16, block: u32, got: usize },
    /// A selected frame gives the constants of one choice more than once.
    #[error("the constants of format {format}, choice {choice} are given twice")]
    ConstantsTwice { format: u16, choice: u16 },
    /// A selected frame gives constants for a choice that is not registered.
    #[error("constants are given for format {format}, choice {choice}, which has no program")]
    ConstantsWithoutChoice { format: u16, choice: u16 },
    /// A selected frame gives a constant block its program cannot take, or omits a needed one.
    #[error("constants of format {format}, choice {choice}, block {block}: {fault}")]
    SelectedConstants {
        format: u16,
        choice: u16,
        block: u32,
        fault: ConstantsFault,
    },
    /// An instance range update does not fit the installed backing.
    #[error(
        "game material input update for declared format {format} rewrites records {first}..{last}, beyond the {installed} records the installed program holds"
    )]
    InstanceRange {
        format: u16,
        first: u32,
        count: u32,
        last: u32,
        installed: usize,
    },
    /// An instance range update's bytes do not match its record count and stride.
    #[error(
        "game material input update for declared format {format} rewrites records {first}..{last} with {got} bytes, but {count} records at stride {stride} need {expected} bytes"
    )]
    InstanceSize {
        format: u16,
        first: u32,
        count: u32,
        last: u32,
        stride: u32,
        expected: usize,
        got: usize,
    },
    /// The instance data does not fit the device's memory budget.
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}

fn slot_label(slot: Option<&usize>) -> String {
    slot.map_or_else(|| "shared stages".to_owned(), usize::to_string)
}
