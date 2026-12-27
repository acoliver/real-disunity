//! The executor's view of a frame: a registry of the resources the frame uses, imported with the
//! arena's lease, and the version every cell of every texture has reached.
//!
//! Each frame builds a new registry, so it never accumulates retired storage. Every texture is
//! imported with version 0 as its contents, which is true of a texture that was created
//! earlier and of a new one, since wgpu fills new textures with zeros. Each write takes the next
//! version of the texture it writes.

use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferView, CheckedView, ContractError, ResourceImportKeys, ResourceLifetime,
    ResourceRegistry, Semantic, TextureRange,
};

use crate::ids::TextureId;

use super::error::OffscreenError;
use super::views::{ViewCache, ViewCounts, ViewKey};

/// The allocations of a texture in the registry. A depth-only render texture has no color; its
/// `primary` allocation, the one copies, readbacks and samples use, is its depth.
#[derive(Clone, Copy)]
pub(super) struct Imported {
    pub(super) primary: AllocationKey,
    pub(super) color: Option<AllocationKey>,
    pub(super) depth: Option<AllocationKey>,
    pub(super) layers: u32,
    pub(super) mips: u32,
    pub(super) size: [u32; 2],
    pub(super) format: wgpu::TextureFormat,
    /// The format of the depth allocation, which a readback of its depth aspect copies by.
    pub(super) depth_format: Option<wgpu::TextureFormat>,
}

#[derive(Hash, PartialEq, Eq)]
struct BufferViewKey {
    allocation: AllocationKey,
    range: Range<u64>,
    version: u32,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct TextureAllocation(usize);

/// What a build has written to one allocation: how many writes it took, and the version of each
/// cell it wrote. Two allocations in the same state give the same versions to the same writes.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct WrittenState {
    counter: u32,
    cells: BTreeMap<(u32, u32), u32>,
}

impl WrittenState {
    /// Takes back a write of `cell` that found it at version `before`.
    pub(super) fn undo(&mut self, cell: (u32, u32), before: u32) {
        self.counter = self.counter.saturating_sub(1);
        if before == 0 {
            self.cells.remove(&cell);
        } else {
            self.cells.insert(cell, before);
        }
    }
}

fn writes_match(
    counter: u32,
    cells: impl Iterator<Item = ((u32, u32), u32)>,
    held: &WrittenState,
) -> bool {
    counter == held.counter && cells.eq(held.cells.iter().map(|(&cell, &version)| (cell, version)))
}

pub(super) struct Tracker {
    pub(super) registry: ResourceRegistry,
    lease: FrameLease,
    textures: FxHashMap<TextureId, Imported>,
    primaries: FxHashMap<TextureId, wgpu::Texture>,
    allocations: FxHashMap<wgpu::Texture, AllocationKey>,
    generations: FxHashMap<AllocationKey, u64>,
    texture_indices: FxHashMap<AllocationKey, TextureAllocation>,
    buffer_versions: FxHashMap<AllocationKey, u32>,
    cells: BTreeMap<(AllocationKey, u32, u32), u32>,
    counters: BTreeMap<AllocationKey, u32>,
    buffers: FxHashMap<wgpu::Buffer, AllocationKey>,
    buffer_views: RefCell<FxHashMap<BufferViewKey, BufferView>>,
    views: ViewCache,
    registered_views: Cell<u64>,
}

impl Tracker {
    pub(super) fn new(lease: FrameLease) -> Self {
        Self::reusing_keys(lease, ResourceImportKeys::default())
    }

    pub(super) fn reusing_keys(lease: FrameLease, keys: ResourceImportKeys) -> Self {
        Self {
            registry: ResourceRegistry::reusing_import_keys(keys),
            lease,
            textures: FxHashMap::default(),
            primaries: FxHashMap::default(),
            allocations: FxHashMap::default(),
            generations: FxHashMap::default(),
            texture_indices: FxHashMap::default(),
            buffer_versions: FxHashMap::default(),
            cells: BTreeMap::new(),
            counters: BTreeMap::new(),
            buffers: FxHashMap::default(),
            buffer_views: RefCell::new(FxHashMap::default()),
            views: ViewCache::default(),
            registered_views: Cell::new(0),
        }
    }

    /// The textures the frame has planned a write of, which a later frame finds written.
    pub(super) fn written_textures(&self) -> Vec<TextureId> {
        self.textures
            .iter()
            .filter(|(_, imported)| self.counters.contains_key(&imported.primary))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Whether the frame has not planned a write of `id`: not imported, or imported and not written.
    pub(super) fn is_unwritten(&self, id: TextureId) -> bool {
        self.textures
            .get(&id)
            .is_none_or(|imported| !self.counters.contains_key(&imported.primary))
    }

    pub(super) fn imported(&self, id: TextureId) -> Option<Imported> {
        self.textures.get(&id).copied()
    }

    /// The texture of the runtime that `imported(id).primary` stands for.
    pub(super) fn primary_texture(&self, id: TextureId) -> Option<&wgpu::Texture> {
        self.primaries.get(&id)
    }

    /// Imports a texture the first time the frame uses it.
    pub(super) fn import(
        &mut self,
        id: TextureId,
        color: Option<&wgpu::Texture>,
        depth: Option<&wgpu::Texture>,
        generation: u64,
    ) -> Result<Imported, ContractError> {
        if let Some(imported) = self.textures.get(&id) {
            return Ok(*imported);
        }
        let color_key = color
            .map(|texture| self.import_backing(texture))
            .transpose()?;
        let depth_key = depth
            .map(|texture| self.import_backing(texture))
            .transpose()?;
        let (Some(primary), Some(texture)) = (color_key.or(depth_key), color.or(depth)) else {
            return Err(ContractError::Pipeline);
        };
        let imported = Imported {
            primary,
            color: color_key,
            depth: depth_key,
            // A volume is one cell however deep it is: its levels are bound whole, in a 3D view.
            layers: if texture.dimension() == wgpu::TextureDimension::D3 {
                1
            } else {
                texture.depth_or_array_layers()
            },
            mips: texture.mip_level_count(),
            size: [texture.width(), texture.height()],
            format: texture.format(),
            depth_format: depth.map(wgpu::Texture::format),
        };
        self.generations.extend(
            color_key
                .into_iter()
                .chain(depth_key)
                .map(|key| (key, generation)),
        );
        self.textures.insert(id, imported);
        self.primaries.insert(id, texture.clone());
        Ok(imported)
    }

    /// Whether the writes to `key` still match the state held by a list.
    pub(super) fn agrees_with(&self, key: AllocationKey, held: &WrittenState) -> bool {
        let counter = self.counters.get(&key).copied().unwrap_or(0);
        let cells = self
            .cells
            .range((key, 0, 0)..=(key, u32::MAX, u32::MAX))
            .map(|(&(_, mip, layer), &version)| ((mip, layer), version));
        writes_match(counter, cells, held)
    }

    /// What the build has written to the allocation `key` so far.
    pub(super) fn written_state(&self, key: AllocationKey) -> WrittenState {
        WrittenState {
            counter: self.counters.get(&key).copied().unwrap_or(0),
            cells: self
                .cells
                .range((key, 0, 0)..=(key, u32::MAX, u32::MAX))
                .map(|(&(_, mip, layer), &version)| ((mip, layer), version))
                .collect(),
        }
    }

    pub(super) fn texture_generation(&self, key: AllocationKey) -> u64 {
        self.generations.get(&key).copied().unwrap_or_default()
    }

    pub(super) fn import_backing(
        &mut self,
        texture: &wgpu::Texture,
    ) -> Result<AllocationKey, ContractError> {
        if let Some(key) = self.allocations.get(texture) {
            return Ok(*key);
        }
        let key =
            self.registry
                .import_leased(texture, &self.lease, Semantic::Unspecified, Some(0))?;
        self.allocations.insert(texture.clone(), key);
        self.texture_indices
            .insert(key, TextureAllocation(self.texture_indices.len()));
        Ok(key)
    }

    pub(super) fn texture_stamp(&self, key: AllocationKey) -> (TextureAllocation, u32) {
        (
            self.texture_indices[&key],
            self.counters.get(&key).copied().unwrap_or(0),
        )
    }

    pub(super) fn reuse_sampled_views(&self, count: usize) {
        self.registered_views
            .set(self.registered_views.get() + count as u64);
        self.views.note_reused(count);
    }

    pub(super) fn buffer_version(&self, key: AllocationKey) -> u32 {
        self.buffer_versions.get(&key).copied().unwrap_or_default()
    }

    pub(super) fn write_buffer(&mut self, key: AllocationKey, version: u32) {
        self.buffer_versions.insert(key, version);
    }

    /// A buffer of the runtime, imported once. `initial` is the version its contents already
    /// have, or `None` for a buffer the frame writes first.
    pub(super) fn import_buffer(
        &mut self,
        buffer: &wgpu::Buffer,
        lifetime: ResourceLifetime,
        initial: Option<u32>,
    ) -> Result<AllocationKey, ContractError> {
        if let Some(key) = self.buffers.get(buffer) {
            if lifetime == ResourceLifetime::PersistentMutable {
                self.registry.upgrade_buffer_lifetime(*key, lifetime)?;
            }
            return Ok(*key);
        }
        let key = self.registry.import_buffer(buffer, lifetime, initial)?;
        self.buffers.insert(buffer.clone(), key);
        if let Some(version) = initial {
            self.write_buffer(key, version);
        }
        Ok(key)
    }

    pub(super) fn buffer_view(
        &self,
        key: AllocationKey,
        range: Range<u64>,
        version: u32,
    ) -> Result<BufferView, ContractError> {
        self.registered_views.set(self.registered_views.get() + 1);
        self.registry.buffer_view(key, range, version)
    }

    /// Shares a checked geometry view only inside this tracker's frame lease.
    pub(super) fn shared_buffer_view(
        &self,
        key: AllocationKey,
        range: Range<u64>,
        version: u32,
    ) -> Result<(BufferView, bool), ContractError> {
        self.registered_views.set(self.registered_views.get() + 1);
        let cache_key = BufferViewKey {
            allocation: key,
            range: range.clone(),
            version,
        };
        if let Some(view) = self.buffer_views.borrow().get(&cache_key) {
            return Ok((view.clone(), false));
        }
        let view = self.registry.buffer_view(key, range, version)?;
        self.buffer_views
            .borrow_mut()
            .insert(cache_key, view.clone());
        Ok((view, true))
    }

    /// A view of one mip and layer at `version`.
    pub(super) fn cell_view(
        &self,
        key: AllocationKey,
        cell: (u32, u32),
        aspect: wgpu::TextureAspect,
        version: u32,
    ) -> Result<CheckedView, ContractError> {
        let range = TextureRange::single(cell.0, cell.1, aspect);
        self.shared_view(key, range, version, None)
    }

    pub(super) fn registered_views(&self) -> u64 {
        self.registered_views.get()
    }

    /// How the build's draws got their texture views.
    pub(super) fn view_counts(&self) -> ViewCounts {
        self.views.counts()
    }

    /// The view of `range` at `version`, made once for the build and shared by every draw that
    /// binds it. A `dimension` of `None` is the registry's choice for the range.
    pub(super) fn shared_view(
        &self,
        key: AllocationKey,
        range: TextureRange,
        version: u32,
        dimension: Option<wgpu::TextureViewDimension>,
    ) -> Result<CheckedView, ContractError> {
        self.registered_views.set(self.registered_views.get() + 1);
        let cache_key = ViewKey {
            allocation: key,
            range: range.clone(),
            version,
            dimension,
        };
        self.views.get_or_make(cache_key, || match dimension {
            Some(dimension) => self.registry.view_dimension(key, range, version, dimension),
            None => self.registry.view(key, range, version),
        })
    }

    /// A view of one mip of one layer of a texture, in the dimension its binding declares.
    pub(super) fn level_view(
        &self,
        key: AllocationKey,
        cell: (u32, u32),
        dimension: wgpu::TextureViewDimension,
        version: u32,
    ) -> Result<CheckedView, ContractError> {
        let range = TextureRange::single(cell.0, cell.1, wgpu::TextureAspect::All);
        self.shared_view(key, range, version, Some(dimension))
    }

    pub(super) fn cell(&self, key: AllocationKey, mip: u32, layer: u32) -> u32 {
        self.cells.get(&(key, mip, layer)).copied().unwrap_or(0)
    }

    /// The version of each level, from the base, a draw binds of a texture. A level is bound when
    /// its layers agree and it holds what the frame last wrote to it: the base level's version,
    /// or a write of its own (a mip chain written one level at a time, as a depth pyramid is, or
    /// generated from a base an earlier frame wrote). The first level never written while the
    /// base was is where the binding stops: the engine writes the base level of a render texture
    /// and generates no other, so that level holds nothing the frame made.
    ///
    /// # Errors
    /// Fails with `MixedVersions` when the layers of the base level differ, since no level can be
    /// bound then. `None` means the allocation has no writes and all levels are at version zero.
    pub(super) fn sampled_levels(
        &self,
        id: TextureId,
        imported: Imported,
    ) -> Result<Option<Vec<u32>>, OffscreenError> {
        if !self.counters.contains_key(&imported.primary) {
            return Ok(None);
        }
        let level = |mip| {
            let mut versions =
                (0..imported.layers).map(|layer| self.cell(imported.primary, mip, layer));
            let first = versions.next().unwrap_or(0);
            versions.all(|version| version == first).then_some(first)
        };
        let base = level(0).ok_or(OffscreenError::MixedVersions { texture: id })?;
        let mut versions = vec![base];
        for mip in 1..imported.mips {
            match level(mip) {
                Some(version) if version == base || version != 0 => {
                    versions.push(version);
                }
                _ => break,
            }
        }
        Ok(Some(versions))
    }

    /// Takes one new version for every layer of `mip`, for passes that write a level together,
    /// and returns it. A level whose layers were written at one point is one a sampled read can
    /// bind whole.
    pub(super) fn write_level(&mut self, key: AllocationKey, mip: u32, layers: u32) -> u32 {
        let counter = self.counters.entry(key).or_insert(0);
        *counter += 1;
        let after = *counter;
        for layer in 0..layers {
            self.cells.insert((key, mip, layer), after);
        }
        after
    }

    /// Takes the next version of a cell, and returns the one it had.
    pub(super) fn write(&mut self, key: AllocationKey, mip: u32, layer: u32) -> (u32, u32) {
        let counter = self.counters.entry(key).or_insert(0);
        *counter += 1;
        let after = *counter;
        let before = self.cells.insert((key, mip, layer), after).unwrap_or(0);
        (before, after)
    }
}

#[cfg(test)]
mod written_state_tests {
    use super::{WrittenState, writes_match};
    use std::collections::BTreeMap;

    fn matches(counter: u32, cells: &[((u32, u32), u32)], held: &WrittenState) -> bool {
        writes_match(counter, cells.iter().copied(), held)
    }

    #[test]
    fn allocation_writes_match_without_materializing_a_state() {
        let empty = WrittenState::default();
        assert!(matches(0, &[], &empty));
        let expected = WrittenState {
            counter: 2,
            cells: BTreeMap::from([((0, 0), 1), ((1, 0), 2)]),
        };
        let cells = [((0, 0), 1), ((1, 0), 2)];
        assert!(matches(2, &cells, &expected));
        assert!(!matches(3, &cells, &expected));
        assert!(!matches(2, &cells[..1], &expected));
        assert!(!matches(
            2,
            &[((0, 0), 1), ((1, 0), 2), ((2, 0), 3)],
            &expected
        ));
        assert!(!matches(2, &[((0, 0), 9), cells[1]], &expected));
        assert!(!matches(2, &[cells[0], ((3, 0), 2)], &expected));
    }

    #[test]
    fn agrees_with_matches_written_state_for_unwritten_written_and_neighbouring_keys() {
        use super::Tracker;
        use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};

        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let authority = SubmissionAuthority::new(queue);
        let owner = FrameOwner::new((), &authority);
        let mut tracker = Tracker::new(owner.lease());
        let texture = || {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 2,
                    height: 2,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let first = tracker.import_backing(&texture()).unwrap();
        let neighbour = tracker.import_backing(&texture()).unwrap();
        assert!(tracker.agrees_with(first, &WrittenState::default()));
        tracker.write(first, 0, 0);
        tracker.write(neighbour, 0, 0);
        for key in [first, neighbour] {
            let state = tracker.written_state(key);
            assert_eq!(
                tracker.agrees_with(key, &state),
                state == tracker.written_state(key)
            );
        }
        let first_state = tracker.written_state(first);
        assert!(tracker.agrees_with(first, &first_state));
        tracker.write(first, 1, 0);
        assert!(!tracker.agrees_with(first, &first_state));
    }
}
