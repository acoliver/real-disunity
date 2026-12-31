use rustc_hash::FxHashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::{AllocationKey, CheckedView, ContractError, ResourceLifetime, Semantic, TextureRange};

static NEXT_ALLOCATION: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_key() -> AllocationKey {
    AllocationKey {
        id: NEXT_ALLOCATION.fetch_add(1, Ordering::Relaxed),
        generation: 0,
    }
}

#[derive(Clone)]
pub(super) struct Allocation {
    pub key: AllocationKey,
    pub texture: wgpu::Texture,
    pub lifetime: ResourceLifetime,
    pub semantic: Semantic,
    pub initial: Option<u32>,
    pub view_formats: Vec<wgpu::TextureFormat>,
    pub lease: Option<worldrunner_render_gpu::submission::FrameLease>,
    pub owned: Option<worldrunner_render_gpu::census::Tracked<wgpu::Texture>>,
}

/// Keys include the generation, and the slot is unchanged by replacement.
#[derive(Clone, Default)]
pub(super) struct AllocationIndex(FxHashMap<AllocationKey, usize>);

impl AllocationIndex {
    pub(super) fn slot(&self, key: AllocationKey) -> Result<usize, ContractError> {
        self.find(key).ok_or(ContractError::StaleAllocation(key))
    }

    fn find(&self, key: AllocationKey) -> Option<usize> {
        indexed_slot(&self.0, &key)
    }

    fn insert(&mut self, key: AllocationKey, slot: usize) {
        let previous = self.0.insert(key, slot);
        debug_assert!(previous.is_none());
    }

    pub(super) fn replace(&mut self, old: AllocationKey, new: AllocationKey, slot: usize) {
        let previous = self.0.remove(&old);
        debug_assert_eq!(previous, Some(slot));
        self.insert(new, slot);
    }

    #[cfg(test)]
    fn assert_matches(&self, keys: impl ExactSizeIterator<Item = AllocationKey>) {
        debug_assert_eq!(self.0.len(), keys.len());
        for (slot, key) in keys.enumerate() {
            debug_assert_eq!(self.0.get(&key), Some(&slot));
        }
    }
}

/// What a cached view selects besides its texture.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ViewSelection {
    range: TextureRange,
    dimension: wgpu::TextureViewDimension,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
}

/// Views created for each texture, shared by every registry built from the same import keys so a
/// steady scene creates its views once. The texture handle is part of the key, so a replaced or
/// recreated texture never matches an older view; `retain_imported` drops the rest.
#[derive(Clone, Default)]
struct ViewCache(Arc<Mutex<ViewsByTexture>>);

/// The views made of each texture, with what each selects.
type ViewsByTexture = FxHashMap<wgpu::Texture, Vec<(ViewSelection, wgpu::TextureView)>>;

impl ViewCache {
    fn get_or_create(
        &self,
        texture: &wgpu::Texture,
        selection: ViewSelection,
        create: impl FnOnce(&ViewSelection) -> wgpu::TextureView,
    ) -> wgpu::TextureView {
        let mut cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let views = cache.entry(texture.clone()).or_default();
        if let Some((_, view)) = views.iter().find(|(known, _)| *known == selection) {
            return view.clone();
        }
        let view = create(&selection);
        views.push((selection, view.clone()));
        view
    }

    /// Drops the views of every texture `registry` did not import.
    fn retain_imported(&self, registry: &ResourceRegistry) {
        let mut cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|texture, _| registry.texture_handles.contains_key(texture));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        let cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        cache.values().map(Vec::len).sum()
    }
}

/// Allocation identities from the previous build, indexed by exact GPU backing. Carries no
/// versions, resource uses, or initialization state into the next registry.
#[derive(Clone, Default)]
pub struct ResourceImportKeys {
    textures: FxHashMap<wgpu::Texture, AllocationKey>,
    pub(super) buffers: FxHashMap<wgpu::Buffer, AllocationKey>,
    views: ViewCache,
}

/// Physical identity is shared across cloned imports. Replacements invalidate old views.
#[derive(Clone, Default)]
pub struct ResourceRegistry {
    pub(super) prior_keys: ResourceImportKeys,
    views: ViewCache,
    pub(super) allocations: Vec<Allocation>,
    /// Bumps whenever a backing is replaced under an existing key. A packet-freshness
    /// memo recorded before the bump cannot stand for a packet checked after it.
    pub(super) backing_revision: u64,
    texture_index: AllocationIndex,
    texture_handles: FxHashMap<wgpu::Texture, usize>,
    pub(super) buffers: Vec<super::buffers::BufferAllocation>,
    pub(super) buffer_index: AllocationIndex,
    pub(super) buffer_handles: FxHashMap<wgpu::Buffer, usize>,
    pub(super) retired_buffers: Vec<(AllocationKey, wgpu::Buffer)>,
    retired: Vec<(AllocationKey, wgpu::Texture)>,
}
struct ViewRequest<'a> {
    key: AllocationKey,
    range: TextureRange,
    version: u32,
    dimension: wgpu::TextureViewDimension,
    format: wgpu::TextureFormat,
    held: Option<&'a wgpu::TextureView>,
}

impl ResourceRegistry {
    /// Starts a fresh registry that keeps allocation identities for matching physical backing.
    /// Each import still declares its current lifetime, lease and initial version.
    pub fn reusing_import_keys(prior_keys: ResourceImportKeys) -> Self {
        Self {
            views: prior_keys.views.clone(),
            prior_keys,
            ..Self::default()
        }
    }

    /// Ends import key reuse and returns the identities actually imported in this build.
    pub fn finish_imports(&mut self) -> ResourceImportKeys {
        self.prior_keys = ResourceImportKeys::default();
        self.views.retain_imported(self);
        ResourceImportKeys {
            textures: self
                .allocations
                .iter()
                .map(|a| (a.texture.clone(), a.key))
                .collect(),
            buffers: self
                .buffers
                .iter()
                .map(|a| (a.buffer.clone(), a.key))
                .collect(),
            views: self.views.clone(),
        }
    }

    #[cfg(test)]
    pub(super) fn cached_view_count(&self) -> usize {
        self.views.len()
    }

    fn push_texture(&mut self, entry: Allocation) {
        let slot = self.allocations.len();
        self.texture_index.insert(entry.key, slot);
        self.texture_handles.insert(entry.texture.clone(), slot);
        self.allocations.push(entry);
    }

    pub(super) fn push_buffer(&mut self, entry: super::buffers::BufferAllocation) {
        let slot = self.buffers.len();
        self.buffer_index.insert(entry.key, slot);
        self.buffer_handles.insert(entry.buffer.clone(), slot);
        self.buffers.push(entry);
    }

    #[cfg(test)]
    pub(super) fn assert_allocation_indices(&self) {
        self.texture_index
            .assert_matches(self.allocations.iter().map(|entry| entry.key));
        self.buffer_index
            .assert_matches(self.buffers.iter().map(|entry| entry.key));
        assert_eq!(self.texture_handles.len(), self.allocations.len());
        assert_eq!(self.buffer_handles.len(), self.buffers.len());
        for (slot, entry) in self.allocations.iter().enumerate() {
            assert_eq!(self.texture_handles.get(&entry.texture), Some(&slot));
        }
        for (slot, entry) in self.buffers.iter().enumerate() {
            assert_eq!(self.buffer_handles.get(&entry.buffer), Some(&slot));
        }
    }

    pub(super) fn import_stock(
        &mut self,
        texture: &wgpu::Texture,
        initial: Option<u32>,
        native: Option<&Self>,
    ) -> Result<AllocationKey, ContractError> {
        if let Some(native) = native
            && let Some(&slot) = native.texture_handles.get(texture)
        {
            return self
                .allocation(native.allocations[slot].key)
                .map(|entry| entry.key);
        }
        self.import(
            texture,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            initial,
            &[],
        )
    }

    pub(crate) fn join(&mut self, native: &Self) -> Result<(), ContractError> {
        for entry in &native.allocations {
            if let Some(slot) = join_slot(
                &self.texture_handles,
                &self.texture_index,
                &entry.texture,
                entry.key,
            ) {
                let old = &self.allocations[slot];
                if old.key != entry.key
                    || old.texture != entry.texture
                    || old.initial != entry.initial
                {
                    return Err(ContractError::Identity(entry.key));
                }
            } else {
                self.push_texture(entry.clone());
            }
        }
        for entry in &native.buffers {
            if let Some(slot) = join_slot(
                &self.buffer_handles,
                &self.buffer_index,
                &entry.buffer,
                entry.key,
            ) {
                let old = &self.buffers[slot];
                if old.key != entry.key
                    || old.buffer != entry.buffer
                    || old.initial != entry.initial
                {
                    return Err(ContractError::Identity(entry.key));
                }
            } else {
                self.push_buffer(entry.clone());
            }
        }
        self.retired.extend(native.retired.iter().cloned());
        self.retired_buffers
            .extend(native.retired_buffers.iter().cloned());
        Ok(())
    }

    /// Registers a caller-owned texture. `view_formats` are the reinterpreting view formats it
    /// was created with, empty for none.
    pub fn import(
        &mut self,
        texture: &wgpu::Texture,
        lifetime: ResourceLifetime,
        semantic: Semantic,
        initial: Option<u32>,
        view_formats: &[wgpu::TextureFormat],
    ) -> Result<AllocationKey, ContractError> {
        if let Some((key, _)) = self.retired.iter().find(|(_, retired)| retired == texture) {
            return Err(ContractError::StaleAllocation(*key));
        }
        if let Some(&slot) = self.texture_handles.get(texture) {
            let existing = &self.allocations[slot];
            if (existing.lifetime, existing.semantic, existing.initial)
                != (lifetime, semantic, initial)
                || existing.view_formats != view_formats
            {
                return Err(ContractError::Identity(existing.key));
            }
            if let Some(lease) = &existing.lease {
                lease.check().map_err(ContractError::Lease)?;
            }
            return Ok(existing.key);
        }
        let key = self
            .prior_keys
            .textures
            .get(texture)
            .copied()
            .unwrap_or_else(next_key);
        self.push_texture(Allocation {
            key,
            texture: texture.clone(),
            lifetime,
            semantic,
            initial,
            view_formats: view_formats.to_vec(),
            lease: None,
            owned: None,
        });
        Ok(key)
    }
    /// Imports a texture owned by an external frame capability.
    pub fn import_leased(
        &mut self,
        texture: &wgpu::Texture,
        lease: &worldrunner_render_gpu::submission::FrameLease,
        semantic: Semantic,
        initial: Option<u32>,
    ) -> Result<AllocationKey, ContractError> {
        lease.check().map_err(ContractError::Lease)?;
        if let Some(&slot) = self.texture_handles.get(texture)
            && !self.allocations[slot]
                .lease
                .as_ref()
                .is_some_and(|old| old.same_owner(lease))
        {
            return Err(ContractError::Identity(self.allocations[slot].key));
        }
        let key = self.import(
            texture,
            ResourceLifetime::FrameLocal,
            semantic,
            initial,
            &[],
        )?;
        let slot = self.texture_index.slot(key)?;
        self.allocations[slot].lease = Some(lease.clone());
        Ok(key)
    }
    /// New backing storage has no declared initialized contents. Read-only imports
    /// cannot be replaced; import their new backing with an explicit initial version.
    pub fn replace(
        &mut self,
        key: AllocationKey,
        texture: &wgpu::Texture,
    ) -> Result<AllocationKey, ContractError> {
        let entry = self.allocation(key)?;
        if entry.lease.is_some() {
            return Err(ContractError::Identity(key));
        }
        if entry.lifetime == ResourceLifetime::ImportedReadOnly {
            return Err(ContractError::ReadOnlyReplacement(key));
        }
        if self.texture_handles.contains_key(texture)
            || self.retired.iter().any(|(_, retired)| retired == texture)
        {
            return Err(ContractError::Identity(key));
        }
        let slot = self.texture_index.slot(key)?;
        let entry = &mut self.allocations[slot];
        entry.key.generation = key
            .generation
            .checked_add(1)
            .ok_or(ContractError::Identity(key))?;
        self.backing_revision = self.backing_revision.wrapping_add(1);
        self.retired.push((key, entry.texture.clone()));
        replace_handle(&mut self.texture_handles, &entry.texture, texture, slot);
        entry.texture = texture.clone();
        entry.initial = None;
        entry.view_formats.clear();
        self.texture_index.replace(key, entry.key, slot);
        Ok(entry.key)
    }
    pub(super) fn allocation_slot(&self, key: AllocationKey) -> Result<usize, ContractError> {
        self.texture_index.slot(key)
    }

    pub(super) fn allocation(&self, key: AllocationKey) -> Result<&Allocation, ContractError> {
        let entry = &self.allocations[self.texture_index.slot(key)?];
        if let Some(lease) = &entry.lease {
            lease.check().map_err(ContractError::Lease)?;
        }
        Ok(entry)
    }
    pub fn check_view(&self, view: &CheckedView) -> Result<(), ContractError> {
        self.checked_view(view).map(|_| ())
    }
    pub(super) fn checked_view(&self, view: &CheckedView) -> Result<&Allocation, ContractError> {
        let entry = self.allocation(view.allocation)?;
        if let Some(lease) = &view.lease {
            lease.check().map_err(ContractError::Lease)?;
            if !entry
                .lease
                .as_ref()
                .is_some_and(|owner| owner.same_owner(lease))
            {
                return Err(ContractError::Identity(view.allocation));
            }
        }
        if entry.texture != *view.view.texture() {
            return Err(ContractError::Identity(view.allocation));
        }
        validate_range(entry, &view.range)?;
        Ok(entry)
    }
    pub fn view(
        &self,
        key: AllocationKey,
        range: TextureRange,
        version: u32,
    ) -> Result<CheckedView, ContractError> {
        let entry = self.allocation(key)?;
        validate_range(entry, &range)?;
        let dimension = if range.layers.end - range.layers.start == 1 {
            wgpu::TextureViewDimension::D2
        } else {
            wgpu::TextureViewDimension::D2Array
        };
        self.view_dimension(key, range, version, dimension)
    }
    pub fn view_dimension(
        &self,
        key: AllocationKey,
        range: TextureRange,
        version: u32,
        dimension: wgpu::TextureViewDimension,
    ) -> Result<CheckedView, ContractError> {
        let format = self.allocation(key)?.texture.format();
        self.view_format(key, range, version, dimension, format)
    }
    /// Selects the allocation format or one of its creation-time view formats.
    ///
    /// For example, an anti-aliasing pass can target `Rgba8UnormSrgb` while the
    /// texture uses `Rgba8Unorm` storage. Import its creation-time declaration
    /// with [`Self::create`] or [`super::DeclaredTexture`] before selecting the sRGB view.
    /// [`Self::view`] and [`Self::view_dimension`] keep the allocation format.
    pub fn view_format(
        &self,
        key: AllocationKey,
        range: TextureRange,
        version: u32,
        dimension: wgpu::TextureViewDimension,
        format: wgpu::TextureFormat,
    ) -> Result<CheckedView, ContractError> {
        self.view_format_reusing(ViewRequest {
            key,
            range,
            version,
            dimension,
            format,
            held: None,
        })
    }
    /// [`Self::view`] of a single mip and layer in the allocation's format, checked in full, that
    /// takes `held` as its native view when `held` selects exactly that range and a created view
    /// would match it. The caller promises that `held` selects the range it names.
    pub(super) fn view_holding(
        &self,
        key: AllocationKey,
        range: TextureRange,
        version: u32,
        held: &wgpu::TextureView,
    ) -> Result<CheckedView, ContractError> {
        let format = self.allocation(key)?.texture.format();
        self.view_format_reusing(ViewRequest {
            key,
            range,
            version,
            dimension: wgpu::TextureViewDimension::D2,
            format,
            held: Some(held),
        })
    }
    fn view_format_reusing(&self, request: ViewRequest<'_>) -> Result<CheckedView, ContractError> {
        let entry = self.allocation(request.key)?;
        validate_range(entry, &request.range)?;
        validate_view_shape(entry, &request.range, request.dimension)?;
        validate_view_format(entry, request.key, request.format)?;
        let usage = super::declared_texture::view_usage(&entry.texture, request.format);
        let view = self.create_view(entry, &request, usage);
        Ok(CheckedView {
            allocation: request.key,
            range: request.range,
            version: request.version,
            view,
            dimension: request.dimension,
            format: request.format,
            usage,
            lease: entry.lease.clone(),
            _owned: entry.owned.clone(),
        })
    }

    fn create_view(
        &self,
        entry: &Allocation,
        request: &ViewRequest<'_>,
        usage: wgpu::TextureUsages,
    ) -> wgpu::TextureView {
        // A held view of one mip and layer, with the texture's own format and every usage of it,
        // is the view that would be created here.
        let identical = |held: &&wgpu::TextureView| {
            held.texture() == &entry.texture
                && request.dimension == wgpu::TextureViewDimension::D2
                && request.format == entry.texture.format()
                && usage == entry.texture.usage()
                && request.range.aspect == wgpu::TextureAspect::All
                && request.range.mips.len() == 1
                && request.range.layers.len() == 1
        };
        match request.held.filter(identical) {
            Some(held) => held.clone(),
            None => self.views.get_or_create(
                &entry.texture,
                ViewSelection {
                    range: request.range.clone(),
                    dimension: request.dimension,
                    format: request.format,
                    usage,
                },
                |selection| {
                    entry.texture.create_view(&wgpu::TextureViewDescriptor {
                        format: (request.format != entry.texture.format())
                            .then_some(request.format),
                        usage: Some(selection.usage),
                        dimension: Some(request.dimension),
                        aspect: request.range.aspect,
                        base_mip_level: request.range.mips.start,
                        mip_level_count: Some(request.range.mips.end - request.range.mips.start),
                        base_array_layer: request.range.layers.start,
                        array_layer_count: Some(
                            request.range.layers.end - request.range.layers.start,
                        ),
                        ..Default::default()
                    })
                },
            ),
        }
    }
}

fn validate_view_shape(
    entry: &Allocation,
    range: &TextureRange,
    dimension: wgpu::TextureViewDimension,
) -> Result<(), ContractError> {
    let layers = range.layers.end - range.layers.start;
    let width = entry.texture.width();
    let height = entry.texture.height();
    let volume = entry.texture.dimension() == wgpu::TextureDimension::D3;
    let valid = match dimension {
        // A volume is tracked as one cell whatever its depth, and a view of it is whole.
        wgpu::TextureViewDimension::D2 | wgpu::TextureViewDimension::D3 => layers == 1,
        wgpu::TextureViewDimension::D2Array => true,
        wgpu::TextureViewDimension::Cube => {
            layers == 6 && width == height && entry.texture.sample_count() == 1
        }
        wgpu::TextureViewDimension::CubeArray => {
            layers.is_multiple_of(6) && width == height && entry.texture.sample_count() == 1
        }
        wgpu::TextureViewDimension::D1 => false,
    };
    if !valid
        || volume != (dimension == wgpu::TextureViewDimension::D3)
        || (entry.texture.sample_count() > 1
            && (dimension != wgpu::TextureViewDimension::D2 || range.mips.len() != 1))
    {
        return Err(ContractError::Range(entry.key));
    }
    Ok(())
}

fn validate_view_format(
    entry: &Allocation,
    key: AllocationKey,
    format: wgpu::TextureFormat,
) -> Result<(), ContractError> {
    if format != entry.texture.format() && !entry.view_formats.contains(&format) {
        return Err(ContractError::ViewFormat {
            allocation: key,
            format,
        });
    }
    Ok(())
}

fn indexed_slot<K: Eq + Hash>(index: &FxHashMap<K, usize>, key: &K) -> Option<usize> {
    #[cfg(test)]
    super::registry_tests::probe();
    index.get(key).copied()
}

fn join_slot<H: Eq + Hash>(
    handles: &FxHashMap<H, usize>,
    keys: &AllocationIndex,
    handle: &H,
    key: AllocationKey,
) -> Option<usize> {
    let slot = indexed_slot(handles, handle);
    // Only replacement in divergent clones can give the same key to different handles.
    if slot.is_none() && key.generation != 0 {
        keys.find(key)
    } else {
        slot
    }
}

pub(super) fn replace_handle<H: Eq + Hash + Clone>(
    handles: &mut FxHashMap<H, usize>,
    old: &H,
    new: &H,
    slot: usize,
) {
    let previous = handles.remove(old);
    debug_assert_eq!(previous, Some(slot));
    handles.insert(new.clone(), slot);
}

fn validate_range(entry: &Allocation, range: &TextureRange) -> Result<(), ContractError> {
    let texture = &entry.texture;
    let format = texture.format();
    let aspect_valid = match range.aspect {
        wgpu::TextureAspect::All => true,
        wgpu::TextureAspect::DepthOnly => format.has_depth_aspect(),
        wgpu::TextureAspect::StencilOnly => format.has_stencil_aspect(),
        _ => false,
    };
    if !matches!(
        texture.dimension(),
        wgpu::TextureDimension::D2 | wgpu::TextureDimension::D3
    ) || !aspect_valid
        || range.mips.start >= range.mips.end
        || range.mips.end > texture.mip_level_count()
        || range.layers.start >= range.layers.end
        || range.layers.end > texture.depth_or_array_layers()
    {
        return Err(ContractError::Range(entry.key));
    }
    Ok(())
}
