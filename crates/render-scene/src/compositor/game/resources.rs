//! Buffers, textures and samplers a game's passes use, created and owned by the renderer from
//! the game's declarations, and the program runtime the passes draw with.
//!
//! A game describes each resource as data: a buffer's role and initial bytes, a texture's
//! format, extent, mip chain and texels, a sampler's descriptor. The renderer generation creates
//! it, admits it against the memory census and counts it there, and hands back a handle.
//! A texture every factory of the generation may declare is made once and shared
//! ([`GameResources::declare_shared_texture`]). The game
//! fills buffers through [`GameResources::write`], which stages the bytes in the frame like any
//! other upload, and binds resources by handle ([`GameResources::import_buffer`] and its
//! siblings, [`GameResources::vertex_input`], [`GameResources::indices`]). It never holds the
//! device, the queue or a resource of its own. Everything is released with the generation.
use super::declared_textures::{
    GameTextureDeclaration, TextureIdentity, beyond_limits, refuse, unsampleable, upload,
};
use super::level_import::{LevelAccess, import_level};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use worldrunner_render_gpu::census::{ResourceClass, Tracked};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{FrameError, PrepareContext};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{
    ExternalHold, Import, ImportedIndices, ImportedVertexInput, ProgramRuntime,
};

/// What a declared buffer is bound as. Every declared buffer can also be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameBufferUsage {
    Uniform,
    /// A storage buffer; the shaders' declaration says whether it is read-only.
    Storage,
    Vertex,
    Index,
}

/// A buffer a game declares: its role and its initial contents, which fix its size.
#[derive(Clone, Copy, Debug)]
pub struct GameBufferDeclaration<'a> {
    /// Names the buffer in errors, labels and the census.
    pub label: &'a str,
    pub usage: GameBufferUsage,
    /// The initial bytes, at least one. Zeros for a buffer the game writes before it is read.
    pub contents: &'a [u8],
}

macro_rules! handle {
    ($(#[$doc:meta])* $name:ident, $kind:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name {
            store: u64,
            index: u32,
        }

        impl $name {
            const KIND: &'static str = $kind;
        }
    };
}

handle!(
    /// A buffer of one [`GameResources`].
    GameBuffer,
    "game buffer"
);
handle!(
    /// A texture of one [`GameResources`].
    GameTexture,
    "game texture"
);
handle!(
    /// A sampler of one [`GameResources`].
    GameSampler,
    "game sampler"
);

/// Why a game resource cannot be made, bound or written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GameResourceError {
    /// The handle was made by another generation's or another factory's resources.
    #[error("the {0} belongs to another game resource store")]
    Foreign(&'static str),
    /// The declaration cannot be created as given.
    #[error("game resource {label}: {reason}")]
    Declaration { label: String, reason: String },
    /// The device's memory cannot hold the declaration beside everything live and reserved.
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
    /// A write outside the buffer, or not aligned to four bytes.
    #[error("write of {len} bytes at {offset} into game buffer {label} of {size} bytes")]
    Write {
        label: String,
        offset: u64,
        len: u64,
        size: u64,
    },
    /// A buffer bound as something its usage does not allow.
    #[error("game buffer {label} is a {usage:?} buffer, not {wanted}")]
    Usage {
        label: String,
        usage: GameBufferUsage,
        wanted: &'static str,
    },
    /// A block transfer into the texture `label` that cannot be made.
    #[error("block transfer into {label}: {reason}")]
    Transfer { label: String, reason: String },
    /// A readback of the texture or target `label` that cannot be made or delivered.
    #[error("readback of {label}: {reason}")]
    Readback { label: String, reason: String },
    /// A window readback of the target `label` that cannot be declared, asked for or delivered.
    #[error("window readback of {label}: {error}")]
    Window {
        label: String,
        error: WindowReadbackError,
    },
    /// An import of one level of the texture or target `label` that cannot be made.
    #[error("import of a level of {label}: {reason}")]
    Import { label: String, reason: String },
    /// The device could not create the resource `label` the census admitted.
    #[error("game resource {label}: the device could not create it: {reason}")]
    Allocation { label: String, reason: String },
}

impl From<GameResourceError> for FrameError {
    fn from(error: GameResourceError) -> Self {
        Self::FeaturePreparation {
            feature: "game resources",
            reason: error.to_string(),
        }
    }
}

struct DeclaredBuffer {
    label: String,
    usage: GameBufferUsage,
    buffer: Tracked<wgpu::Buffer>,
    /// Keeps the buffer's bytes counted in the program runtime's budget while it lives.
    _hold: ExternalHold,
}

/// A declared texture; a shared one is held by every store that declared it.
#[derive(Clone)]
struct DeclaredTexture {
    label: String,
    texture: Arc<Tracked<wgpu::Texture>>,
    view: wgpu::TextureView,
    dimension: wgpu::TextureViewDimension,
    bytes: u64,
}

#[derive(Default)]
struct Store {
    buffers: Vec<DeclaredBuffer>,
    textures: Vec<DeclaredTexture>,
    samplers: Vec<wgpu::Sampler>,
    /// The index in `textures` of each shared texture this store declared, by label.
    shared: HashMap<String, u32>,
    /// Keeps the bytes of each texture in `textures` counted in this factory's runtime ledger
    /// while the store lives. A shared texture is held once by every store that declared it,
    /// since each factory counts it against the device budget.
    texture_holds: Vec<ExternalHold>,
    /// Bytes of the declared buffers and textures.
    bytes: u64,
    /// The transfers and readbacks the game asked for and the frames that recorded them.
    work: work::WorkQueue,
}

/// The textures declared shared in one renderer generation, by label, with what their first
/// declaration declared. Every factory's store of the generation holds the same table.
#[derive(Clone, Default)]
pub(crate) struct SharedTextures(
    Arc<parking_lot::RwLock<HashMap<String, (TextureIdentity, DeclaredTexture)>>>,
);

/// Numbers every store, so a handle of one is refused by another.
static NEXT_STORE: AtomicU64 = AtomicU64::new(1);

/// A game feature holds its resources while any thread records its passes.
const _: () = worldrunner_render_post::assert_send_sync::<GameResources>();

/// The resources and program runtime of one factory in one renderer generation. Cloning shares
/// them; they are released when the generation and every feature it built are dropped.
#[derive(Clone)]
pub struct GameResources {
    generation: Arc<std::sync::OnceLock<u64>>,
    id: u64,
    device: wgpu::Device,
    authority: SubmissionAuthority,
    store: Arc<parking_lot::RwLock<Store>>,
    shared: SharedTextures,
    targets: Arc<parking_lot::RwLock<Option<Arc<super::targets::TargetStore>>>>,
    runtime: Arc<parking_lot::RwLock<ProgramRuntime>>,
}

impl GameResources {
    /// The resources of a factory on the renderer's device and authority, sharing `shared`
    /// with the generation's other factories. The program runtime shares the device's budget
    /// with the census, so every factory's runtime is admitted against what the device has
    /// left after what the census counts.
    pub(crate) fn new(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        shared: SharedTextures,
    ) -> Self {
        let budget = AllocationBudget(authority.census().capacity().unwrap_or(u64::MAX));
        let mut runtime = ProgramRuntime::new(device.clone(), authority.clone(), budget);
        runtime.count_viewer();
        Self {
            generation: Arc::default(),
            id: NEXT_STORE.fetch_add(1, Ordering::Relaxed),
            device: device.clone(),
            authority: authority.clone(),
            store: Arc::default(),
            shared,
            targets: Arc::default(),
            runtime: Arc::new(parking_lot::RwLock::new(runtime)),
        }
    }

    /// The submission authority the resources were made on, which owns the census they are
    /// admitted against.
    #[must_use]
    pub fn authority(&self) -> &SubmissionAuthority {
        &self.authority
    }

    /// The owning renderer's configuration generation, once installed. Unconfigured
    /// renderers and resources still being built have no generation.
    pub fn renderer_generation(&self) -> Option<u64> {
        self.generation.get().copied()
    }

    pub(in crate::compositor) fn install_generation(&self, generation: u64) {
        self.generation
            .set(generation)
            .expect("game resources installed twice");
    }

    /// The program runtime the factory's passes build programs, sets and draws with, sharing
    /// the device's budget with the census. Do not hold it across a call that borrows it again.
    ///
    /// # Panics
    /// When it is already borrowed.
    pub fn runtime(&self) -> parking_lot::RwLockWriteGuard<'_, ProgramRuntime> {
        self.runtime.write()
    }

    /// Names this factory's store in the engine's records of who holds a shared resource.
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn install_target_store(&self, targets: Arc<super::targets::TargetStore>) {
        *self.targets.write() = Some(targets);
    }

    pub(super) fn owns_target_texture(&self, texture: &wgpu::Texture) -> bool {
        self.targets.read().as_ref().is_some_and(|targets| {
            targets
                .imports()
                .iter()
                .any(|(target, _)| *target == texture)
        })
    }

    /// Bytes of the declared buffers and textures.
    pub fn bytes(&self) -> u64 {
        self.store.read().bytes
    }

    /// Admits `bytes` more against the device budget, which the program runtime counts too:
    /// what the declared resources hold is in its ledger, so one budget bounds both. The hold
    /// keeps the bytes counted while the resource lives. Every caller also counts them in the
    /// census, which the hold says, so a runtime that shares its budget with the census takes
    /// them off it once.
    pub(super) fn admit(&self, label: &str, bytes: u64) -> Result<ExternalHold, GameResourceError> {
        self.fits(label, bytes)?;
        self.runtime
            .read()
            .hold_counted_external(label, bytes)
            .map_err(|error| refuse(label, &error.to_string()))
    }

    /// Whether `bytes` more fit the device budget beside what the census counts, live and
    /// reserved, naming the declaration in a refusal.
    fn fits(&self, label: &str, bytes: u64) -> Result<(), GameResourceError> {
        self.authority
            .census()
            .admits(ResourceClass::Uniform, label, bytes)
            .map_err(GameResourceError::from)
    }

    /// Declares uniform buffers with checked sizes and optional initial bytes.
    /// Missing initial values are zero-filled. Every buffer is counted in the generation's
    /// allocation census and budget.
    pub fn declare_uniforms(
        &self,
        label: &str,
        sizes: &[u64],
        initial: Option<&[&[u8]]>,
    ) -> Result<Vec<GameBuffer>, GameResourceError> {
        if initial.is_some_and(|values| values.len() != sizes.len()) {
            return Err(refuse(label, "uniform initial values must match the sizes"));
        }
        let checked = sizes.iter().enumerate().map(|(index, &size)| {
            let size = usize::try_from(size)
                .map_err(|_| refuse(label, "uniform size does not fit this platform"))?;
            if size == 0 {
                return Err(refuse(label, "a uniform buffer needs at least one byte"));
            }
            let provided = initial.and_then(|values| values.get(index).copied());
            if provided.is_some_and(|bytes| bytes.len() != size) {
                return Err(refuse(
                    label,
                    "uniform initial bytes must match the declared size",
                ));
            }
            let bytes = u64::try_from(size).expect("size checked above");
            let padded = bytes
                .checked_next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
                .ok_or_else(|| refuse(label, "uniform size does not fit this platform"))?;
            Ok((provided, padded))
        });
        let mut planned = Vec::with_capacity(sizes.len());
        for plan in checked {
            planned.push(plan?);
        }
        let total = planned
            .iter()
            .try_fold(0_u64, |sum, (_, bytes)| sum.checked_add(*bytes))
            .ok_or_else(|| refuse(label, "uniform sizes overflow the census budget"))?;
        self.fits(label, total)?;
        let mut created = Vec::with_capacity(planned.len());
        for (provided, bytes) in &planned {
            created.push(self.make_uniform(label, *bytes, *provided)?);
        }
        let mut store = self.store.write();
        store.bytes += total;
        let handles = created
            .into_iter()
            .map(|declared| {
                store.buffers.push(declared);
                GameBuffer {
                    store: self.id,
                    index: index(store.buffers.len()),
                }
            })
            .collect();
        Ok(handles)
    }

    /// Creates one unpublished uniform buffer of `bytes` padded size holding `provided`
    /// bytes, zero-filled past them. The caller admits the whole batch before creating any
    /// buffer, so a refused batch creates nothing.
    fn make_uniform(
        &self,
        label: &str,
        bytes: u64,
        provided: Option<&[u8]>,
    ) -> Result<DeclaredBuffer, GameResourceError> {
        let hold = self.admit(label, bytes)?;
        let census = self.authority.census().clone();
        let device = self.device.clone();
        let create = || {
            census
                .create_buffer(
                    &device,
                    label,
                    ResourceClass::Uniform,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size: bytes,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: provided.is_some(),
                    },
                )
                .map_err(|refusal| refusal.to_string())
        };
        let buffer: Result<Tracked<wgpu::Buffer>, String> = if let Some(bytes) = provided {
            filled(&self.device, create, bytes)
        } else {
            let scope = worldrunner_render_gpu::configuration::AllocationScope::new(&self.device);
            let created = create();
            if created.is_ok() {
                scope
                    .finish()
                    .map_err(|error| error.to_string())
                    .and(created)
            } else {
                scope.finish().ok();
                created
            }
        };
        let buffer = buffer.map_err(|reason| GameResourceError::Allocation {
            label: label.to_owned(),
            reason,
        })?;
        Ok(DeclaredBuffer {
            label: label.to_owned(),
            usage: GameBufferUsage::Uniform,
            buffer,
            _hold: hold,
        })
    }

    /// Creates the buffer `declaration` describes, holding its contents.
    ///
    /// # Errors
    /// [`GameResourceError::Declaration`] for empty contents, and
    /// [`GameResourceError::Memory`] when the census cannot hold it.
    pub fn declare_buffer(
        &self,
        declaration: &GameBufferDeclaration<'_>,
    ) -> Result<GameBuffer, GameResourceError> {
        let label = declaration.label;
        if declaration.contents.is_empty() {
            return Err(refuse(label, "a buffer needs at least one byte"));
        }
        let (usage, class) = match declaration.usage {
            GameBufferUsage::Uniform => (wgpu::BufferUsages::UNIFORM, ResourceClass::Uniform),
            GameBufferUsage::Storage => (wgpu::BufferUsages::STORAGE, ResourceClass::Uniform),
            GameBufferUsage::Vertex => (wgpu::BufferUsages::VERTEX, ResourceClass::Mesh),
            GameBufferUsage::Index => (wgpu::BufferUsages::INDEX, ResourceClass::Mesh),
        };
        let bytes =
            (declaration.contents.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        let hold = self.admit(label, bytes)?;
        let census = self.authority.census().clone();
        let device = self.device.clone();
        let create = || {
            census
                .create_buffer(
                    &device,
                    label,
                    class,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size: bytes,
                        usage: usage | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: true,
                    },
                )
                .map_err(|refusal| refusal.to_string())
        };
        let buffer = filled(&self.device, create, declaration.contents).map_err(|reason| {
            GameResourceError::Allocation {
                label: label.to_owned(),
                reason,
            }
        })?;
        let mut store = self.store.write();
        store.bytes += buffer.size();
        store.buffers.push(DeclaredBuffer {
            label: label.to_owned(),
            usage: declaration.usage,
            buffer,
            _hold: hold,
        });
        Ok(GameBuffer {
            store: self.id,
            index: index(store.buffers.len()),
        })
    }

    /// Creates the texture `declaration` describes, holding its texels or zeros.
    ///
    /// # Errors
    /// [`GameResourceError::Declaration`] for an empty extent, a dimension other than `D2`,
    /// `D2Array` and `D3`, more than one layer for `D2`, a mip count the extent does not have,
    /// a depth or block-compressed 3D texture, texels for a depth format or a 3D texture deeper
    /// than one slice, texels that are not exactly the levels [`GameTextureDeclaration::levels`]
    /// lists, an extent or layer count past the device's limits, or a format the device cannot
    /// sample; [`GameResourceError::Memory`] when the census cannot hold it.
    pub fn declare_texture(
        &self,
        declaration: &GameTextureDeclaration<'_>,
    ) -> Result<GameTexture, GameResourceError> {
        let (declared, hold) = self.create_texture(declaration)?;
        Ok(self.hold_texture(declared, hold))
    }

    /// Declares a texture the generation's other factories may declare too, under the same
    /// label: the first declaration creates it, a later one, from this factory or another, gets
    /// the same texture as a handle of its own store. Every factory that declares it counts it
    /// against the device budget, as it would hold it alone, and holds it once in its runtime's
    /// ledger however often it declares it; the memory census counts it once.
    ///
    /// # Errors
    /// As [`Self::declare_texture`], and [`GameResourceError::Declaration`] when the
    /// declaration differs from the one that created the texture (in format, extent,
    /// dimension, mip count or texels).
    pub fn declare_shared_texture(
        &self,
        declaration: &GameTextureDeclaration<'_>,
    ) -> Result<GameTexture, GameResourceError> {
        let label = declaration.label;
        let identity = declaration.identity();
        let differs = || {
            refuse(
                label,
                "the declaration differs from the shared texture of that label",
            )
        };
        let existing = self.shared.0.read().get(label).cloned();
        let Some((first, declared)) = existing else {
            let (declared, hold) = self.create_texture(declaration)?;
            self.shared
                .0
                .write()
                .insert(label.to_owned(), (identity, declared.clone()));
            let texture = self.hold_texture(declared, hold);
            self.store
                .write()
                .shared
                .insert(label.to_owned(), texture.index);
            return Ok(texture);
        };
        if first != identity {
            return Err(differs());
        }
        if let Some(&index) = self.store.read().shared.get(label) {
            return Ok(GameTexture {
                store: self.id,
                index,
            });
        }
        let hold = self.admit(label, declared.bytes)?;
        let texture = self.hold_texture(declared, hold);
        self.store
            .write()
            .shared
            .insert(label.to_owned(), texture.index);
        Ok(texture)
    }

    /// Creates a declared texture, admitted against the census, with the hold that keeps its
    /// bytes counted, but not yet held by a store.
    fn create_texture(
        &self,
        declaration: &GameTextureDeclaration<'_>,
    ) -> Result<(DeclaredTexture, ExternalHold), GameResourceError> {
        let descriptor = declaration.descriptor()?;
        beyond_limits(&self.device.limits(), &descriptor)?;
        if let Some(reason) = unsampleable(declaration.format, self.device.features()) {
            return Err(refuse(declaration.label, &reason));
        }
        let bytes = worldrunner_render_gpu::census::texture_backing_bytes(&descriptor);
        let hold = self.admit(declaration.label, bytes)?;
        let census = self.authority.census();
        let texture = match declaration.texels {
            Some(texels) => census.track_texture(
                ResourceClass::Texture,
                declaration.label,
                upload(&self.device, &self.authority, declaration, texels)?,
            ),
            None => census
                .create_texture(
                    &self.device,
                    declaration.label,
                    ResourceClass::Texture,
                    &descriptor,
                )
                .map_err(GameResourceError::from)?,
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(declaration.dimension),
            ..wgpu::TextureViewDescriptor::default()
        });
        let declared = DeclaredTexture {
            label: declaration.label.to_owned(),
            texture: Arc::new(texture),
            view,
            dimension: declaration.dimension,
            bytes,
        };
        Ok((declared, hold))
    }

    /// Holds an admitted texture in this store, counting its bytes, with the hold that keeps
    /// them in the runtime's ledger.
    fn hold_texture(&self, declared: DeclaredTexture, hold: ExternalHold) -> GameTexture {
        let mut store = self.store.write();
        store.bytes += declared.bytes;
        store.textures.push(declared);
        store.texture_holds.push(hold);
        GameTexture {
            store: self.id,
            index: index(store.textures.len()),
        }
    }

    /// Creates a sampler with `descriptor`. Samplers are not counted against the census.
    pub fn declare_sampler(&self, descriptor: &wgpu::SamplerDescriptor<'_>) -> GameSampler {
        let mut store = self.store.write();
        store.samplers.push(self.device.create_sampler(descriptor));
        GameSampler {
            store: self.id,
            index: index(store.samplers.len()),
        }
    }

    /// The whole buffer for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_buffer(
        &self,
        semantic: EngineSemantic,
        buffer: GameBuffer,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer(&store, buffer)?;
        Ok(Import::buffer(semantic, (*declared.buffer).clone()))
    }

    /// The texture, through its declared view, for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_texture(
        &self,
        semantic: EngineSemantic,
        texture: GameTexture,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.texture(&store, texture)?;
        Ok(Import::texture_view(
            semantic,
            wgpu::Texture::clone(&declared.texture),
            declared.view.clone(),
            declared.dimension,
        ))
    }

    /// Level `level.mip` of layer `level.layer` of a declared texture as a 2D view of exactly
    /// that level, for the binding sourced from `semantic`: a `texture_2d` the shader samples
    /// or loads at its level 0. [`GameTargets::import_level`](super::GameTargets::import_level)
    /// does the same for a target.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle, and
    /// [`GameResourceError::Import`], naming the texture, for a 3D texture, a mip or layer
    /// outside the texture, or a texture without the usage `access` needs: a declared texture
    /// is sampled, never a storage image.
    pub fn import_texture_level(
        &self,
        semantic: EngineSemantic,
        texture: GameTexture,
        level: GameLevel,
        access: LevelAccess,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.texture(&store, texture)?;
        import_level(
            &declared.label,
            &declared.texture,
            semantic,
            level,
            access,
            wgpu::TextureViewDimension::D2,
        )
    }

    /// The sampler for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_sampler(
        &self,
        semantic: EngineSemantic,
        sampler: GameSampler,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = store
            .samplers
            .get(self.slot(sampler.store, sampler.index, GameSampler::KIND)?)
            .ok_or(GameResourceError::Foreign(GameSampler::KIND))?;
        Ok(Import::sampler(semantic, declared.clone()))
    }

    /// A vertex buffer as a draw reads it: `stride` bytes a step, feeding `attributes`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle and
    /// [`GameResourceError::Usage`] for a buffer not declared as vertex data.
    pub fn vertex_input(
        &self,
        buffer: GameBuffer,
        stride: u64,
        step: wgpu::VertexStepMode,
        attributes: Vec<wgpu::VertexAttribute>,
    ) -> Result<ImportedVertexInput, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer_as(&store, buffer, GameBufferUsage::Vertex)?;
        Ok(ImportedVertexInput {
            buffer: (*declared.buffer).clone(),
            stride,
            step,
            attributes,
        })
    }

    /// The indices `range` of an index buffer, of `format`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle and
    /// [`GameResourceError::Usage`] for a buffer not declared as indices. A range past the
    /// buffer is the draw's to refuse.
    pub fn indices(
        &self,
        buffer: GameBuffer,
        format: wgpu::IndexFormat,
        range: Range<u32>,
    ) -> Result<ImportedIndices, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer_as(&store, buffer, GameBufferUsage::Index)?;
        Ok(ImportedIndices {
            buffer: (*declared.buffer).clone(),
            format,
            first: range.start,
            count: range.end.saturating_sub(range.start),
            base_vertex: 0,
        })
    }

    /// Stages `bytes` into `buffer` at `offset` in the frame `context` prepares, in staging
    /// order with the frame's other uploads. A frame that is cancelled copies nothing.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle and
    /// [`GameResourceError::Write`] for a range outside the buffer or not aligned to four bytes.
    pub fn write(
        &self,
        context: &mut PrepareContext<'_>,
        buffer: GameBuffer,
        offset: u64,
        bytes: &[u8],
    ) -> Result<(), GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer(&store, buffer)?;
        let len = bytes.len() as u64;
        let size = declared.buffer.size();
        let aligned = offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && len.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        if !aligned || offset.checked_add(len).is_none_or(|end| end > size) {
            return Err(GameResourceError::Write {
                label: declared.label.clone(),
                offset,
                len,
                size,
            });
        }
        context.upload_buffer(&declared.buffer, offset, bytes);
        Ok(())
    }

    fn slot(&self, store: u64, index: u32, kind: &'static str) -> Result<usize, GameResourceError> {
        if store != self.id {
            return Err(GameResourceError::Foreign(kind));
        }
        usize::try_from(index).map_err(|_| GameResourceError::Foreign(kind))
    }

    fn buffer<'a>(
        &self,
        store: &'a Store,
        buffer: GameBuffer,
    ) -> Result<&'a DeclaredBuffer, GameResourceError> {
        store
            .buffers
            .get(self.slot(buffer.store, buffer.index, GameBuffer::KIND)?)
            .ok_or(GameResourceError::Foreign(GameBuffer::KIND))
    }

    fn texture<'a>(
        &self,
        store: &'a Store,
        texture: GameTexture,
    ) -> Result<&'a DeclaredTexture, GameResourceError> {
        store
            .textures
            .get(self.slot(texture.store, texture.index, GameTexture::KIND)?)
            .ok_or(GameResourceError::Foreign(GameTexture::KIND))
    }

    fn buffer_as<'a>(
        &self,
        store: &'a Store,
        buffer: GameBuffer,
        usage: GameBufferUsage,
    ) -> Result<&'a DeclaredBuffer, GameResourceError> {
        let declared = self.buffer(store, buffer)?;
        if declared.usage != usage {
            return Err(GameResourceError::Usage {
                label: declared.label.clone(),
                usage: declared.usage,
                wanted: match usage {
                    GameBufferUsage::Vertex => "vertex data",
                    GameBufferUsage::Index => "indices",
                    GameBufferUsage::Uniform => "a uniform buffer",
                    GameBufferUsage::Storage => "a storage buffer",
                },
            });
        }
        Ok(declared)
    }
}

#[cfg(test)]
#[path = "allocation_tests.rs"]
mod allocation_tests;
#[path = "resource_work.rs"]
mod work;
pub use work::{
    GameBlockDestination, GameLevel, GameReadback, GameWindowDeclaration, GameWindowRead,
    GameWindowReadback, GameWindowRequest, MAX_WINDOW_SLOTS, WINDOW_FORMATS, WindowReadbackError,
};

/// The buffer `create` makes, mapped, holding `contents`. A device that cannot make it, almost always for
/// lack of memory, hands back an invalid buffer with no mapped range; the error scope and the
/// mapping failure are the reason, so the declaration is refused instead of panicking.
fn filled(
    device: &wgpu::Device,
    create: impl FnOnce() -> Result<Tracked<wgpu::Buffer>, String>,
    contents: &[u8],
) -> Result<Tracked<wgpu::Buffer>, String> {
    let scope = worldrunner_render_gpu::configuration::AllocationScope::new(device);
    let buffer = create()?;
    let written = buffer
        .get_mapped_range_mut(..)
        .map(|mut view| view.slice(..contents.len()).copy_from_slice(contents))
        .map_err(|error| error.to_string());
    if written.is_ok() {
        buffer.unmap();
    }
    scope.finish().map_err(|error| error.to_string())?;
    written.map(|()| buffer)
}

/// The index of the entry just pushed into a list of `len`.
fn index(len: usize) -> u32 {
    u32::try_from(len - 1).expect("fewer than 2^32 declared resources")
}
