//! Typed fail-closed validation failures for renderer-domain scene closure.

use thiserror::Error;

/// One violated invariant inside a composed [`crate::scene::RenderScene`].
///
/// Every constructor of the scene model validates its own closure before
/// adopting content, so a scene value and its parts are never observed in a
/// state that violates these invariants. The error carries the exact part
/// and the offending quantities so a refusal is attributable to one rule.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SceneValidationError {
    #[error("declared vertex format id {id} is outside the scene format table")]
    UnknownDeclaredFormat { id: u16 },
    #[error("packed skin declaration requires a skinned vertex format")]
    PackedSkinOnRigidFormat,
    #[error("skinned vertex format requires a packed skin declaration")]
    MissingPackedSkinDeclaration,
    #[error("packed skin declaration must use at least one joint")]
    PackedSkinJointCountZero,
    #[error("packed skin declaration uses {declared} joints but its skeleton has {skeleton}")]
    PackedSkinJointCountOutOfRange { declared: usize, skeleton: usize },
    #[error("declared vertex format stride must be a positive multiple of four")]
    DeclaredVertexStride,
    #[error("declared vertex attribute {index} extends past its format stride")]
    DeclaredAttributeOutsideStride { index: usize },
    #[error("declared vertex format repeats shader location {location}")]
    DuplicateDeclaredAttributeLocation { location: u32 },
    #[error("declared vertex level {part} has {observed} bytes, not a multiple of stride {stride}")]
    DeclaredVertexByteLength {
        part: &'static str,
        observed: usize,
        stride: u32,
    },
    #[error("declared vertex format handle {handle} is outside 0..{limit}")]
    DeclaredVertexFormatOutOfRange { handle: u32, limit: usize },
    #[error("object transform is non-finite or outside the supported range")]
    ObjectTransformRange,
    #[error("object transform has a singular linear basis")]
    SingularObjectTransform,

    #[error("texture channel index {observed} is outside 0..4")]
    InvalidTextureChannel { observed: u32 },
    #[error("{part} does not support custom material scalar channels")]
    UnsupportedMaterialChannels { part: &'static str },
    #[error("{part} selects {channel:?}, which its texture format does not store")]
    MissingTextureChannel {
        part: &'static str,
        channel: super::TextureChannel,
    },
    #[error("{part} requires a valid DX10 DDS texture format")]
    InvalidMaterialTextureFormat { part: &'static str },
    /// An entry added with `RenderScene::append_resources` failed validation.
    #[error("appended {table} {index}: {source}")]
    AppendedEntry {
        /// The table the entry was added to: texture, material or mesh.
        table: &'static str,
        /// The position of the entry in the table after the append.
        index: usize,
        /// The violated invariant.
        #[source]
        source: Box<SceneValidationError>,
    },
    /// One `RenderScene::replace_resources` batch names the same entry twice.
    #[error("a batch replaces {resource} {handle} more than once")]
    DuplicateReplacement { resource: &'static str, handle: u32 },
    #[error("environment specular intensity {observed} exceeds 64000000 millionths")]
    EnvironmentIntensity { observed: u32 },
    #[error("celestial mesh material {material:?} cannot use alpha blending")]
    CelestialBlendMaterial { material: super::MaterialHandle },
    #[error("terrain surface material {material:?} cannot use alpha blending")]
    TerrainBlendMaterial { material: super::MaterialHandle },
    #[error("unsupported scene input: {part}")]
    UnsupportedInput { part: &'static str },
    #[error("invalid HDR post quantity: {part}")]
    PostSettings { part: &'static str },
    /// Mesh ceilings must be present per level, positive and strictly increasing.
    #[error("mesh LOD distances require one positive, strictly increasing ceiling per level")]
    LodDistances,
    /// A light direction is not a quantized unit vector.
    #[error("scene direction must be a unit vector in micro-units")]
    DirectionNotNormalized,
    /// A mandatory collection was empty.
    #[error("{part} must not be empty")]
    EmptyCollection {
        /// The scene part whose collection was empty.
        part: &'static str,
    },
    /// A checked dimension, count, or byte computation left the `u64` range.
    #[error("{part} dimension or byte arithmetic overflowed")]
    ArithmeticOverflow {
        /// The scene part whose computation overflowed.
        part: &'static str,
    },
    /// A texel grid carried zero width or height.
    #[error("{part} dimensions {width}x{height} must both be strictly positive")]
    InvalidDimensions {
        /// The scene part carrying the grid.
        part: &'static str,
        /// Authored width.
        width: u32,
        /// Authored height.
        height: u32,
    },
    /// A mip chain count exceeds the addressable levels of its grid.
    #[error("{part} mip count {observed} exceeds addressable level count {maximum}")]
    MipOverflow {
        /// The scene part carrying the mip chain.
        part: &'static str,
        /// Authored mip count.
        observed: u32,
        /// Highest legal mip count for the grid dimensions.
        maximum: u32,
    },
    /// A byte payload length did not satisfy its exact format arithmetic.
    #[error("{part} byte length {observed} does not satisfy its format ({reason})")]
    ByteLengthMismatch {
        /// The scene part carrying the payload.
        part: &'static str,
        /// Why the length violated the format.
        reason: &'static str,
        /// The payload length the format requires.
        expected: u64,
        /// The payload length observed.
        observed: u64,
    },
    /// An encoded container arrived with zero bytes although its encoding
    /// requires a non-empty payload.
    #[error("{part} encoding {encoding:?} requires a non-empty payload")]
    EmptyEncodedPayload {
        /// The scene part carrying the payload.
        part: &'static str,
        /// The container encoding that requires content.
        encoding: &'static str,
    },
    /// One referenced handle lies outside the addressed table.
    #[error("{part} references {resource} handle {handle} outside 0..{limit}")]
    HandleOutOfRange {
        /// The scene part carrying the reference.
        part: &'static str,
        /// The referenced resource table.
        resource: &'static str,
        /// The offending handle value.
        handle: u32,
        /// The exclusive upper bound of the table.
        limit: u64,
    },
    /// One index buffer entry lies outside its LOD's vertex table.
    #[error("{part} index {index} lies outside vertex count {limit}")]
    IndexOutOfRange {
        /// The scene part carrying the index buffer.
        part: &'static str,
        /// The offending index.
        index: u64,
        /// The vertex count bounding legal indices.
        limit: u64,
    },
    /// An index buffer does not describe whole triangles.
    #[error("{part} carries {observed} indices, not a multiple of three")]
    NonTriangleList {
        /// The scene part carrying the index buffer.
        part: &'static str,
        /// The offending index count.
        observed: u64,
    },
    /// LOD level indices are not contiguous and zero-based.
    #[error(
        "{part} level at position {position} carries index {observed} but {expected} is required"
    )]
    LodOrdering {
        /// The scene part carrying the LOD chain.
        part: &'static str,
        /// The zero-based position of the offending level.
        position: usize,
        /// The required contiguous index.
        expected: u8,
        /// The authored index.
        observed: u8,
    },
    /// A rotation quaternion is not normalized in micro-units to within the
    /// quantization tolerance.
    #[error("{part} rotation is not normalized in micro-units within the quantization tolerance")]
    RotationNotNormalized {
        /// The scene part carrying the rotation.
        part: &'static str,
    },
    /// An integer quantity lies outside its inclusive range.
    #[error("{part} value {observed} lies outside {minimum}..={maximum}")]
    RangeViolation {
        /// The scene part carrying the quantity.
        part: &'static str,
        /// Inclusive lower bound.
        minimum: u64,
        /// Inclusive upper bound.
        maximum: u64,
        /// The offending value.
        observed: u64,
    },
    /// A grading control has no governed shader implementation.
    #[error(
        "{part} value {observed} is unsupported: governed rendering supports only neutral {neutral}; no shader consumer exists"
    )]
    UnsupportedColorGrading {
        /// The unsupported grading field.
        part: &'static str,
        /// The authored value in micro-units.
        observed: u32,
        /// The supported neutral value in micro-units.
        neutral: u64,
    },
    /// Shadow cascade extents do not strictly increase.
    #[error("{part} cascade extent at position {position} does not strictly increase")]
    CascadeNotIncreasing {
        /// The scene part carrying the cascades.
        part: &'static str,
        /// The zero-based position of the offending cascade.
        position: usize,
    },
    /// A skinned LOD influence table does not match its vertex table.
    #[error("skin influence count {observed} differs from vertex count {expected}")]
    SkinInfluenceCount { expected: usize, observed: usize },
    /// One source weight row is neither fully weighted nor explicitly zero-weighted.
    #[error("skin weights for vertex {vertex} sum to {observed}, expected 255 or 0")]
    SkinWeightSum { vertex: usize, observed: u16 },
    /// A joint lane addresses outside the LOD skeleton.
    #[error("vertex {vertex} skin lane {lane} references joint {joint} outside 0..{limit}")]
    SkinJointOutOfRange {
        vertex: usize,
        lane: usize,
        joint: u8,
        limit: usize,
    },
    /// A skeleton hierarchy references a parent that does not precede its child.
    #[error("skeleton parent {parent} does not precede child joint {joint}")]
    SkeletonParentAfterChild { joint: usize, parent: u32 },
    /// A skin resource table is empty or has inconsistent per-joint arrays.
    #[error("{part} count {observed} differs from expected count {expected}")]
    SkinResourceCount {
        part: &'static str,
        expected: usize,
        observed: usize,
    },
    /// A skinned object does not name a pose resource.
    #[error("skinned scene object has no skin pose")]
    MissingSkinPose,
    /// An instance pose and its skeleton have different joint counts.
    #[error("skin pose has {pose_joints} joints but skeleton has {skeleton_joints}")]
    SkinPoseJointCountMismatch {
        pose_joints: usize,
        skeleton_joints: usize,
    },
    /// The camera far plane does not lie strictly beyond the near plane.
    #[error("{part} far plane must lie strictly beyond the near plane")]
    PlaneOrdering {
        /// The scene part carrying the planes.
        part: &'static str,
    },
    /// A terrain grid byte length did not match its declared dimensions.
    #[error("{part} grid carries {observed} samples but its dimensions require {expected}")]
    TerrainSampleCount {
        /// The scene part carrying the grid.
        part: &'static str,
        /// The required sample count.
        expected: u64,
        /// The observed sample count.
        observed: u64,
    },
    /// A terrain material index lies outside the palette.
    #[error("{part} material index {index} lies outside palette limit {limit}")]
    MaterialIndexOutOfRange {
        /// The scene part carrying the material grid.
        part: &'static str,
        /// The offending palette index.
        index: u8,
        /// The exclusive upper bound of the palette.
        limit: u64,
    },
    /// A rectangle extent is not strictly positive.
    #[error("{part} extent must be strictly positive")]
    ExtentNotPositive {
        /// The scene part carrying the rectangle.
        part: &'static str,
    },
}
