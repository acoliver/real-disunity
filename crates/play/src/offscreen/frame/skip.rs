use worldrunner_world_simulation::graphics::TextureRef;

/// Why a record was left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Skip {
    StaleCamera,
    StaleTarget,
    StaleSource,
    StaleMaterial,
    ShaderUnavailable,
    SourceUnavailable,
    NoBlitSource,
    PartialViewport,
    /// A copy or blit source that names a global texture, which a record never does.
    GlobalSource,
    /// A draw of a renderer list that no earlier record made, or that reads a culling result no
    /// earlier record made.
    UnknownList,
    /// A clear or a draw with no render target bound, or a target that names the camera's own
    /// when the camera has none.
    UnboundTarget,
    /// A target, a source, a global or a release that names a temporary render texture no
    /// allocation made, or one already released.
    UnknownTemporary,
    /// A target that names a cube face or a slice past the first, which a render texture here
    /// does not have.
    UnsupportedSlice,
    /// A target that names a mip level its texture lacks.
    NoSuchMip,
    /// A target that names more color targets than a pass draws into (eight).
    TooManyColorTargets,
    /// A target that names one texture as more than one of its color targets.
    RepeatedColorTarget,
    /// A target whose color textures differ in size at its mip.
    ColorSizeMismatch,
    /// A target that names a color target after one that names nothing, which would take the
    /// place of the output of the empty one.
    EmptyColorSlot,
    /// A mesh draw of a mesh the host's store does not hold.
    MeshUnavailable,
    /// A mesh draw of a sub-mesh number past the mesh's sub-meshes.
    NoSuchSubmesh,
    /// A mesh draw of a pass number past the shader's passes.
    NoSuchPass,
    /// A mesh draw of a mesh with nothing to draw, or of a sub-mesh with no indices.
    EmptyMesh,
    /// A batch draw over a compute buffer the host does not hold.
    BufferUnavailable,
    /// A batch draw whose pass tags name no pass of the material's shader.
    NoTaggedPass,
    /// A draw whose instance count a buffer holds, on a device that cannot draw with one.
    IndirectUnsupported,
}

/// Why a renderer was left out of the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RendererSkip {
    MeshUnavailable,
    /// No slot names a material.
    NoMaterial,
    /// The slots name materials, but the first of them left out names a shader the host has no
    /// program for (a null or sourceless shader reference, or a shader that failed to load).
    ShaderUnavailable,
    /// The slots name materials, but the first of them left out is not in the snapshot.
    StaleMaterial,
    EmptySlot,
    /// A skinned mesh renderer the snapshot leaves out because its skin names no root bone that is
    /// in the world, so nothing says where its mesh goes. It is counted once for the frame.
    SkinnedNotDrawn,
}

impl RendererSkip {
    /// The renderer skip for a slot whose material `material()` left out for `skip`.
    pub(super) fn of_material(skip: Skip) -> Self {
        match skip {
            Skip::StaleMaterial => Self::StaleMaterial,
            _ => Self::ShaderUnavailable,
        }
    }
}

/// What kind of texture a reference names, for reports.
pub(super) fn texture_kind(texture: &TextureRef) -> &'static str {
    match texture {
        TextureRef::None | TextureRef::Unsent => "none",
        TextureRef::Global(_) => "global",
        TextureRef::Temporary(_) => "temporary",
        TextureRef::Render(_) => "render",
        TextureRef::Asset(_) => "asset",
    }
}
