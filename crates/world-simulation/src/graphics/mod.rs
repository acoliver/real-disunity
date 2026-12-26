//! The graphics resources a world carries for a host that draws: shaders, materials, render
//! textures, compute shaders and buffers, the global shader state and the offscreen work scripts
//! record each frame.
//!
//! The world stores and validates these; it draws nothing. A host reads them through the
//! accessors on [`World`] when it extracts a frame.
//!
//! Destroying a resource that something still names is allowed, which is the engine's choice:
//! the name goes stale instead of keeping the resource alive. A stale id reads as an error
//! ([`GraphicsError::StaleShader`] and its siblings). A texture property that names a destroyed
//! render texture reads as [`TextureRef::Unsent`] through [`World::live_texture`]. Offscreen work
//! that names a destroyed render texture stays in the list, and the host skips it when the id no
//! longer resolves.
mod active_pass;
mod camera_buffers;
mod commands;
mod compute;
mod context;
mod draw_batch;
pub(crate) mod draw_placement;
pub mod environment;
mod material;
mod material_versions;
mod mesh_versions;
mod offscreen;
mod ordered_globals;
mod properties;
mod readback;
mod render_sets;
mod render_texture;
mod renderer_lists;
mod slab;
pub mod snapshot;
mod sprite_view;
mod take_phases;

pub use crate::ui_geometry::{
    GeometryQuad, GeometryQuads, MAX_UI_INDICES, MAX_UI_VERTICES, UiExtraUv, UiGeometry, UiVertex,
};
pub use active_pass::ActivePass;
pub use camera_buffers::CameraBuffers;
pub use commands::{MAX_COLOR_TARGETS, TargetRef};
pub use compute::{
    ComputeBindings, ComputeContents, ComputeKernel, MAX_COMPUTE_BUFFER_BYTES,
    MAX_COMPUTE_TOTAL_BYTES, WorldComputeBuffer, WorldComputeShader,
};
pub use context::MAX_CULL_PLANES;
pub use draw_batch::{DrawBatch, INDIRECT_ARGS_BYTES, MAX_BATCH_PASS_TAGS, MAX_BATCH_VISIBLE};
pub use environment::Environment;
pub use material::{GlobalShaderState, MaterialEdit, WorldMaterial};
pub use offscreen::{DrawTopology, MAX_OFFSCREEN_WORK, OffscreenWork};
pub use properties::{
    BASE_COLOR, MAIN_COLOR, MAIN_TEXTURE, MAX_NAME_BYTES, MAX_PROPERTIES_PER_KIND,
    MAX_PROPERTY_ARRAY_ELEMENTS, PropertyValue, ShaderProperties, TextureRef, TextureSlot,
};
pub use readback::{MAX_PENDING_READBACKS, MAX_READBACK_TEXELS};
pub use render_texture::{MAX_VOLUME_DEPTH, WorldRenderTexture, WorldSampler, dimension};
pub use renderer_lists::{MAX_LIST_PASS_TAGS, RendererListDesc};
pub use snapshot::{
    CameraView, GeneratedColour, GraphicsSnapshot, RendererMesh, RendererSetError, RendererView,
    SharedSection, WorldLight, check_renderer_sets,
};
pub use take_phases::TakePhase;

use slab::Slab;

/// Most shaders, materials and render textures a world holds, each.
const MAX_SHADERS: usize = 1 << 16;
const MAX_MATERIALS: usize = 1 << 20;
const MAX_RENDER_TEXTURES: usize = 1 << 16;
const MAX_COMPUTE_SHADERS: usize = 1 << 16;
const MAX_COMPUTE_BUFFERS: usize = 1 << 16;

/// Why a graphics call was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphicsError {
    #[error("the shader id is stale")]
    StaleShader,
    #[error("the material id is stale")]
    StaleMaterial,
    #[error("the render texture id is stale")]
    StaleRenderTexture,
    #[error("names hold 1 to 256 bytes")]
    InvalidName,
    #[error("values must be finite")]
    NotFinite,
    #[error("a texture property names a nonzero asset or a live render texture")]
    InvalidTexture,
    #[error("a vector or matrix array property holds 1 to 1023 elements")]
    InvalidPropertyArrayLength,
    #[error("a set of properties holds at most 1024 values of one kind")]
    TooManyProperties,
    #[error("a material or the global state holds at most 256 keywords or disabled passes")]
    TooManyKeywords,
    #[error("a shader source needs a file name of 1 to 1024 bytes")]
    InvalidShaderSource,
    #[error(
        "a render texture needs a size of 1 to 16384, depth bits 0, 16, 24 or 32 and 1 to 15 mips"
    )]
    InvalidRenderTexture,
    #[error("the offscreen work names a pass below -1 or a mip level the texture lacks")]
    InvalidOffscreen,
    #[error("the camera of offscreen work must be a live camera component")]
    NotCamera,
    #[error("a camera's buffers name one to eight color render textures, none twice")]
    InvalidCameraBuffers,
    #[error("the compute shader id is stale")]
    StaleComputeShader,
    #[error("the compute buffer id is stale")]
    StaleComputeBuffer,
    #[error(
        "a compute shader holds at most 256 kernels, each with a thread group size of at most 1024 by 1024 by 64 and 1024 threads"
    )]
    InvalidComputeShader,
    #[error("the compute shader has no kernel with this index")]
    InvalidKernel,
    #[error(
        "a compute buffer needs a count of at least 1, a stride that is a multiple of 4 from 4 to 2048, at most 256 MiB, and a world holds at most 1 GiB of them"
    )]
    InvalidComputeBuffer,
    #[error("the data range lies outside the compute buffer")]
    ComputeRange,
    #[error(
        "a pixel read needs a non-empty rectangle inside the render texture of at most 67108864 texels"
    )]
    ReadbackRect,
    #[error("the pixel request is unknown, taken already or from an earlier frame")]
    UnknownReadback,
    #[error("the pixel data must hold width * height * 4 floats")]
    ReadbackLength,
    #[error("an environment's intensities are not negative")]
    InvalidEnvironment,
}

impl GraphicsError {
    /// Whether the error is an id that names nothing, as opposed to a rejected value.
    pub fn is_stale(self) -> bool {
        matches!(
            self,
            Self::StaleShader
                | Self::StaleMaterial
                | Self::StaleRenderTexture
                | Self::StaleComputeShader
                | Self::StaleComputeBuffer
        )
    }
}

macro_rules! graphics_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);
        impl $name {
            /// The id as 64 bits for a foreign caller: the slot in the low half and the
            /// generation, from 1, in the high half. Zero never names a resource.
            pub fn to_bits(self) -> u64 {
                self.0
            }
            /// An id from bits [`Self::to_bits`] gave. Whether it names a live resource is the
            /// world's to answer.
            pub fn from_bits(bits: u64) -> Self {
                Self(bits)
            }
        }
    };
}

graphics_id!(
    /// A shader registered in a world.
    ShaderId
);
graphics_id!(
    /// A material of a world.
    MaterialId
);
graphics_id!(
    /// A render texture of a world.
    RenderTextureId
);
graphics_id!(
    /// A compute shader registered in a world.
    ComputeShaderId
);
graphics_id!(
    /// A compute buffer of a world.
    ComputeBufferId
);

/// Where a shader's programs are: the serialized file the shader object lives in, as the
/// reader names it, and the object's path id in that file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderSource {
    pub file: String,
    pub path_id: i64,
}

/// A shader registered by name. A shader without a source is one the engine supplies itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldShader {
    pub name: String,
    pub source: Option<ShaderSource>,
}

impl ShaderSource {
    pub(crate) fn validate(&self) -> Result<(), GraphicsError> {
        if self.file.is_empty() || self.file.len() > 1024 {
            return Err(GraphicsError::InvalidShaderSource);
        }
        Ok(())
    }
}

impl WorldShader {
    pub(crate) fn validate(&self) -> Result<(), GraphicsError> {
        properties::check_name(&self.name)?;
        self.source.as_ref().map_or(Ok(()), ShaderSource::validate)
    }
}

/// The graphics state of one world.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct GraphicsState {
    #[cfg(test)]
    snapshot_rebuilds: Vec<&'static str>,
    graphics_measurements: Option<GraphicsMeasurements>,
    retained_snapshot: snapshot::RetainedSnapshot,
    /// The last renderer revision given out. It outlives every retained renderer table, so a
    /// table read from nothing never repeats a revision an earlier snapshot carried.
    renderer_revision: u64,
    shader_revision: u64,
    material_membership: u64,
    light_settings_revision: u64,
    texture_revision: u64,
    environment_revision: u64,
    shaders: Slab<WorldShader>,
    materials: Slab<WorldMaterial>,
    #[cfg(feature = "ui")]
    shader_materials: std::collections::BTreeMap<ShaderId, std::collections::BTreeSet<u64>>,
    mesh_material_epoch: u64,
    default_sprite_material: Option<MaterialId>,
    render_textures: Slab<WorldRenderTexture>,
    compute_shaders: Slab<compute::ComputeShaderEntry>,
    compute_buffers: Slab<WorldComputeBuffer>,
    /// Bytes the live compute buffers hold.
    compute_bytes: u64,
    global: GlobalShaderState,
    /// The global state as it was before the first change since the work was last taken, which
    /// the next take's replay starts from. `None` while nothing has changed.
    global_start: Option<GlobalShaderState>,
    /// The global values and keywords written directly since the last record, which the next
    /// record, or the take, is preceded by as ordered records.
    direct_writes: ordered_globals::DirectWrites,
    /// The states of materials that the frame's draws named, apart from the materials' own.
    versions: material_versions::MaterialVersions,
    /// Draw indices still naming each mesh's own identity.
    mesh_versions: mesh_versions::MeshVersions,
    /// The scene's ambient light and default reflection.
    environment: Environment,
    offscreen: Vec<OffscreenWork>,
    /// The handles the frame's records issued, which later records of the frame may name.
    handles: std::collections::BTreeSet<u64>,
    /// The renderer lists among the handles.
    lists: std::collections::BTreeSet<u64>,
    /// The pass immediate-mode draws use; not part of the snapshot.
    active_pass: Option<ActivePass>,
    /// The pixel reads scripts asked for and nobody took.
    readbacks: readback::Readbacks,
    /// The render textures destroyed after a record of the frame named them; the frame's snapshot
    /// keeps their descriptions.
    retired_textures: std::collections::BTreeMap<RenderTextureId, WorldRenderTexture>,
    /// The target buffers of the cameras whose scripts set them. An entry outlives its camera
    /// until the next set, and a read answers only for a live camera.
    camera_buffers: std::collections::BTreeMap<crate::ComponentHandle, CameraBuffers>,
    /// The renderers the frame's camera renders draw, fixed when each was recorded.
    render_sets: render_sets::RenderSets,
    /// Counts the changes that may alter which renderers are drawable; a set made at one count
    /// serves every record until the count moves.
    drawable_epoch: u64,
    /// Counts the layout revision bumps that carry no change-ledger entry, so a retained
    /// reader cannot tell which object they concern.
    unattributed_layout: u64,
    /// Counts the edits that change what an ancestry node reads: a component added or removed
    /// from an object, an object's active flag, or its parent.
    pub(crate) ui_parts_epoch: u64,
}

impl GraphicsState {
    /// Notes a hierarchy or enabled revision bump that records no presentation change for an
    /// object. A retained renderer table treats the next take as unable to localize it.
    pub(crate) fn note_unattributed_layout(&mut self) {
        self.unattributed_layout += 1;
    }

    /// Drops the offscreen work of the previous frame that nobody took.
    pub(crate) fn begin_frame(&mut self) {
        self.offscreen.clear();
        self.direct_writes.clear();
        self.global_start = None;
        self.versions.clear();
        self.mesh_versions.clear();
        self.handles.clear();
        self.lists.clear();
        self.readbacks.clear();
        self.retired_textures.clear();
        self.render_sets.clear();
    }

    pub(crate) fn new() -> Self {
        Self {
            #[cfg(test)]
            snapshot_rebuilds: Vec::new(),
            graphics_measurements: None,
            retained_snapshot: snapshot::RetainedSnapshot::new(),
            renderer_revision: 0,
            shader_revision: 0,
            material_membership: 0,
            light_settings_revision: 0,
            texture_revision: 0,
            environment_revision: 0,
            shaders: Slab::new(MAX_SHADERS),
            materials: Slab::new(MAX_MATERIALS),
            #[cfg(feature = "ui")]
            shader_materials: std::collections::BTreeMap::new(),
            mesh_material_epoch: 0,
            default_sprite_material: None,
            render_textures: Slab::new(MAX_RENDER_TEXTURES),
            compute_shaders: Slab::new(MAX_COMPUTE_SHADERS),
            compute_buffers: Slab::new(MAX_COMPUTE_BUFFERS),
            compute_bytes: 0,
            global: GlobalShaderState::new(),
            global_start: None,
            direct_writes: ordered_globals::DirectWrites::new(),
            versions: material_versions::MaterialVersions::new(),
            mesh_versions: mesh_versions::MeshVersions::new(),
            environment: Environment::new(),
            offscreen: Vec::new(),
            handles: std::collections::BTreeSet::new(),
            lists: std::collections::BTreeSet::new(),
            active_pass: None,
            readbacks: readback::Readbacks::new(),
            retired_textures: std::collections::BTreeMap::new(),
            camera_buffers: std::collections::BTreeMap::new(),
            render_sets: render_sets::RenderSets::new(),
            drawable_epoch: 0,
            unattributed_layout: 0,
            ui_parts_epoch: 0,
        }
    }
}

use crate::{World, WorldError};

impl World {
    /// Registers a shader.
    pub fn create_shader(&mut self, shader: WorldShader) -> Result<ShaderId, WorldError> {
        shader.validate()?;
        Ok(ShaderId(self.graphics.shaders.insert(shader)?))
    }

    /// Replaces a shader's name and source. Materials that use it keep using it.
    pub fn update_shader(&mut self, id: ShaderId, shader: WorldShader) -> Result<(), WorldError> {
        shader.validate()?;
        *self
            .graphics
            .shaders
            .get_mut(id.0)
            .ok_or(GraphicsError::StaleShader)? = shader;
        self.graphics.shader_revision += 1;
        #[cfg(feature = "ui")]
        self.note_ui_shader_change(id);
        Ok(())
    }

    /// Removes a shader. Materials that name it keep the stale id.
    pub fn destroy_shader(&mut self, id: ShaderId) -> Result<(), WorldError> {
        self.graphics
            .shaders
            .remove(id.0)
            .map(drop)
            .ok_or(WorldError::Graphics(GraphicsError::StaleShader))?;
        self.graphics.shader_revision += 1;
        #[cfg(feature = "ui")]
        self.note_ui_shader_change(id);
        Ok(())
    }

    pub fn shader(&self, id: ShaderId) -> Result<&WorldShader, WorldError> {
        Ok(self
            .graphics
            .shaders
            .get(id.0)
            .ok_or(GraphicsError::StaleShader)?)
    }

    /// Every live shader, in slot order.
    pub fn shaders(&self) -> impl Iterator<Item = (ShaderId, &WorldShader)> {
        self.graphics
            .shaders
            .iter()
            .map(|(bits, shader)| (ShaderId(bits), shader))
    }
}

impl World {
    pub(crate) fn note_light_settings_changed(&mut self) {
        self.graphics.light_settings_revision += 1;
    }
}

/// Counters collected on demand from the world between graphics snapshots.
#[derive(Clone, Default)]
pub struct GraphicsMeasurements {
    /// Candidate scans performed since the preceding snapshot.
    pub renderer_scans: u64,
    /// Renderer sets built from the candidate index since the preceding snapshot.
    pub render_set_builds: u64,
    /// Renderer sets served without a build: a repeat of a set the frame already holds, or a set
    /// kept from an earlier frame.
    pub render_set_reuses: u64,
    /// Changes noted that may alter which renderers are drawable, each of which retires every
    /// kept set.
    pub drawable_epoch_bumps: u64,
    /// Names of sections rebuilt by the snapshot.
    pub section_rebuilds: Vec<&'static str>,
    /// Why each renderer table rebuild could not refresh the table it held, one entry per rebuild.
    pub renderer_rebuild_reasons: Vec<&'static str>,
    /// Nanoseconds each phase of the snapshot take spent since the preceding snapshot, indexed by
    /// [`TakePhase`]; read them through [`GraphicsMeasurements::phases`].
    pub(crate) phase_ns: [u64; TakePhase::COUNT],
    /// Bytes of compute buffer contents copied because a write found them still read by a
    /// retained table or a snapshot. A take shares the world's contents and copies none.
    pub cbuf_bytes_cloned: u64,
    /// Bytes of the renderer table (its views at their own size, not what they own) that a take
    /// copied because the previous snapshot still held the table.
    pub renderer_vec_cow_bytes: u64,
}

impl crate::World {
    /// Enables graphics counting for this world without changing its recorded work.
    pub fn enable_graphics_measurements(&mut self) {
        self.graphics
            .graphics_measurements
            .get_or_insert_with(Default::default);
    }

    /// Returns and clears counts once a snapshot has been taken.
    pub fn take_graphics_measurements(&mut self) -> Option<GraphicsMeasurements> {
        self.graphics
            .graphics_measurements
            .as_mut()
            .map(std::mem::take)
    }
}
