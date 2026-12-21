//! Resident GPU bytes by resource class, counted when a resource is created and released when
//! its handle drops.
//!
//! Admission budgets (see [`crate::configuration`]) count declared descriptors. The census
//! counts what was actually created, so a host can report where device memory goes.
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "census/ledger.rs"]
mod ledger;
pub use ledger::{HEADROOM_BYTES, MemoryRefusal, Reservation};

/// What a GPU resource is for. Each class is reported separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceClass {
    /// Material and content textures, including environment maps.
    Texture,
    /// Vertex and index buffers.
    Mesh,
    /// Per-instance data such as transforms and draw records.
    Instance,
    /// Terrain height, splat and page storage.
    TerrainPage,
    /// Shadow map and cascade depth storage.
    ShadowMap,
    /// Frame attachments and post-processing targets.
    RenderTarget,
    /// Uniform and small storage buffers holding per-frame or per-material parameters.
    Uniform,
    /// Upload and readback staging.
    Staging,
}

impl ResourceClass {
    /// Every class, in report order.
    pub const ALL: [Self; 8] = [
        Self::Texture,
        Self::Mesh,
        Self::Instance,
        Self::TerrainPage,
        Self::ShadowMap,
        Self::RenderTarget,
        Self::Uniform,
        Self::Staging,
    ];

    /// A short lowercase name for logs.
    pub fn name(self) -> &'static str {
        match self {
            Self::Texture => "texture",
            Self::Mesh => "mesh",
            Self::Instance => "instance",
            Self::TerrainPage => "terrain_page",
            Self::ShadowMap => "shadow_map",
            Self::RenderTarget => "render_target",
            Self::Uniform => "uniform",
            Self::Staging => "staging",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

type Counters = [AtomicU64; ResourceClass::ALL.len()];

/// A shared tally of live tracked resources. Clones share one tally and one device-local
/// capacity.
#[derive(Clone, Default)]
pub struct MemoryCensus {
    counters: Arc<Counters>,
    /// Bytes counted per owner, alongside the per-class counters.
    owners: Arc<std::sync::Mutex<Vec<(String, u64)>>>,
    /// The adapter's device-local bytes, or zero while they are unknown.
    device_local: Arc<AtomicU64>,
    /// What the host states the device can hold, or zero to derive it from `device_local`.
    stated: Arc<AtomicU64>,
    /// Bytes reserved for resources planned but not yet created.
    reserved: Arc<AtomicU64>,
}

impl fmt::Debug for MemoryCensus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MemoryCensus")
            .field(&self.snapshot())
            .finish()
    }
}

impl MemoryCensus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records how much device-local memory the adapter has, for [`Self::capacity`]. Zero means
    /// unknown.
    pub fn set_device_local(&self, bytes: u64) {
        self.device_local.store(bytes, Ordering::Relaxed);
    }

    /// The adapter's device-local bytes where they are known.
    pub fn device_local(&self) -> Option<u64> {
        Some(self.device_local.load(Ordering::Relaxed)).filter(|&bytes| bytes > 0)
    }

    /// Counts `bytes` under `class` for `owner`, naming who holds them.
    pub fn track_owned(&self, class: ResourceClass, owner: &str, bytes: u64) -> CensusEntry {
        self.count_named(class, owner, bytes)
    }

    pub(super) fn count_named(&self, class: ResourceClass, owner: &str, bytes: u64) -> CensusEntry {
        self.counters[class.index()].fetch_add(bytes, Ordering::Relaxed);
        self.add_owner(owner, bytes);
        CensusEntry {
            counters: Arc::clone(&self.counters),
            owners: Arc::clone(&self.owners),
            holds: Arc::new(AtomicU64::new(1)),
            class,
            owner: Arc::from(owner),
            bytes,
        }
    }

    fn add_owner(&self, owner: &str, bytes: u64) {
        if owner.is_empty() || bytes == 0 {
            return;
        }
        let mut owners = self
            .owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Owner totals report who holds what; a total past u64 saturates.
        if let Some(entry) = owners.iter_mut().find(|(name, _)| name == owner) {
            entry.1 = entry.1.saturating_add(bytes);
        } else {
            owners.push((owner.to_owned(), bytes));
        }
    }

    /// The bytes currently counted in each class, with the top owners.
    pub fn snapshot(&self) -> CensusSnapshot {
        let classes = std::array::from_fn(|index| self.counters[index].load(Ordering::Relaxed));
        let mut owners = self
            .owners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        owners.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        CensusSnapshot { classes, owners }
    }

    /// Creates a buffer for `owner` once its size is admitted, and counts it under `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when it does not fit; nothing is created.
    pub fn create_buffer(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::BufferDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, crate::census::MemoryRefusal> {
        self.admit_bytes(class, owner, descriptor.size)?;
        let scope = crate::configuration::AllocationScope::new(device);
        let buffer = device.create_buffer(descriptor);
        let entry = self.count_named(class, owner, buffer.size());
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: descriptor.size,
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(buffer, entry))
    }

    /// Creates an initialised buffer for `owner` once its contents are admitted, and counts it
    /// under `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when it does not fit; nothing is created.
    pub fn create_buffer_init(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::util::BufferInitDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, crate::census::MemoryRefusal> {
        use wgpu::util::DeviceExt;
        self.admit_bytes(class, owner, descriptor.contents.len() as u64)?;
        let scope = crate::configuration::AllocationScope::new(device);
        let buffer = device.create_buffer_init(descriptor);
        let entry = self.count_named(class, owner, buffer.size());
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: descriptor.contents.len() as u64,
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(buffer, entry))
    }

    /// Creates an initialised buffer for `owner` without admission, for storage a counted
    /// configuration's `AllocationSet` already admitted, and counts it under `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when the device reports a failed
    /// allocation inside the scope.
    pub fn create_buffer_init_reserved(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::util::BufferInitDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, crate::census::MemoryRefusal> {
        use wgpu::util::DeviceExt;
        let scope = crate::configuration::AllocationScope::new(device);
        let buffer = device.create_buffer_init(descriptor);
        let entry = self.count_named(class, owner, buffer.size());
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: descriptor.contents.len() as u64,
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(buffer, entry))
    }

    /// Creates a buffer for `owner` without admission, for storage a counted configuration's
    /// `AllocationSet` already admitted, and counts it under `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when the device reports a failed
    /// allocation inside the scope.
    pub fn create_buffer_reserved(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::BufferDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, crate::census::MemoryRefusal> {
        let scope = crate::configuration::AllocationScope::new(device);
        let buffer = device.create_buffer(descriptor);
        let entry = self.count_named(class, owner, buffer.size());
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: descriptor.size,
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(buffer, entry))
    }

    /// Creates a reusable staging buffer for `owner` without admission, for the frame upload
    /// pool the census funds from headroom below device-local capacity, and counts it under
    /// `Staging`. The caller must keep the returned [`Tracked`] alive for the buffer's use.
    pub fn create_staging_buffer(
        &self,
        device: &wgpu::Device,
        owner: &str,
        descriptor: &wgpu::BufferDescriptor<'_>,
    ) -> Tracked<wgpu::Buffer> {
        let buffer = device.create_buffer(descriptor);
        let entry = self.count_named(ResourceClass::Staging, owner, buffer.size());
        Tracked::new(buffer, entry)
    }

    /// Counts an already created texture's backing bytes under `class` and `owner`, for textures
    /// another helper creates (uploads, filtered copies).
    pub fn track_texture(
        &self,
        class: ResourceClass,
        owner: &str,
        texture: wgpu::Texture,
    ) -> Tracked<wgpu::Texture> {
        let entry = self.count_named(class, owner, texture_bytes(&texture));
        Tracked::new(texture, entry)
    }

    /// Creates a texture for `owner` once its backing bytes are admitted, and counts it under
    /// `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when it does not fit; nothing is created.
    pub fn create_texture(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::TextureDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Texture>, crate::census::MemoryRefusal> {
        self.admit_bytes(class, owner, texture_backing_bytes(descriptor))?;
        let scope = crate::configuration::AllocationScope::new(device);
        let texture = device.create_texture(descriptor);
        let entry = self.count_named(class, owner, texture_backing_bytes(descriptor));
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: texture_backing_bytes(descriptor),
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(texture, entry))
    }

    /// Creates a query set for `owner` once its counter storage is admitted, and counts it under
    /// `class`. Timestamp queries use eight bytes per query.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when it does not fit; nothing is created.
    pub fn create_query_set(
        &self,
        device: &wgpu::Device,
        owner: &str,
        descriptor: &wgpu::QuerySetDescriptor<'_>,
    ) -> Result<Tracked<wgpu::QuerySet>, crate::census::MemoryRefusal> {
        let bytes = u64::from(descriptor.count).saturating_mul(8);
        let class = ResourceClass::Staging;
        self.admit_bytes(class, owner, bytes)?;
        let scope = crate::configuration::AllocationScope::new(device);
        let query_set = device.create_query_set(descriptor);
        let entry = self.count_named(class, owner, bytes);
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes,
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(query_set, entry))
    }

    /// Creates a texture for `owner` without admission, for storage a counted configuration's
    /// `AllocationSet` already admitted, and counts it under `class`.
    ///
    /// # Errors
    /// [`MemoryRefusal`](crate::census::MemoryRefusal) when the device reports a failed
    /// allocation inside the scope.
    pub fn create_texture_reserved(
        &self,
        device: &wgpu::Device,
        owner: &str,
        class: ResourceClass,
        descriptor: &wgpu::TextureDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Texture>, crate::census::MemoryRefusal> {
        let scope = crate::configuration::AllocationScope::new(device);
        let texture = device.create_texture(descriptor);
        let entry = self.count_named(class, owner, texture_backing_bytes(descriptor));
        scope
            .finish()
            .map_err(|error| crate::census::MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes: texture_backing_bytes(descriptor),
                free: self.free().unwrap_or(0),
                cause: error
                    .is_out_of_memory()
                    .then(|| std::io::Error::other(error.to_string())),
            })?;
        Ok(Tracked::new(texture, entry))
    }
}

/// Bytes a texture with `descriptor` occupies: every mip level and layer, times the sample
/// count, at the backing block size. Formats without a single-plane block size count zero.
pub fn texture_backing_bytes(descriptor: &wgpu::TextureDescriptor<'_>) -> u64 {
    let Some(block) = crate::configuration::backing_block_bytes(descriptor.format) else {
        return 0;
    };
    let (block_width, block_height) = descriptor.format.block_dimensions();
    let blocks: u64 = (0..descriptor.mip_level_count)
        .filter_map(|level| descriptor.mip_level_size(level))
        .map(|size| {
            u64::from(size.width.div_ceil(block_width))
                * u64::from(size.height.div_ceil(block_height))
                * u64::from(size.depth_or_array_layers)
        })
        .sum();
    blocks * u64::from(block) * u64::from(descriptor.sample_count)
}

/// [`texture_backing_bytes`] of a created texture, from its own size, levels, samples and
/// format.
pub fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    texture_backing_bytes(&wgpu::TextureDescriptor {
        label: None,
        size: texture.size(),
        mip_level_count: texture.mip_level_count(),
        sample_count: texture.sample_count(),
        dimension: texture.dimension(),
        format: texture.format(),
        usage: texture.usage(),
        view_formats: &[],
    })
}

/// Bytes per class at one moment, and the bytes counted per owner.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CensusSnapshot {
    classes: [u64; ResourceClass::ALL.len()],
    /// Owners by bytes, largest first; entries at zero bytes are absent.
    owners: Vec<(String, u64)>,
}

impl CensusSnapshot {
    pub fn get(&self, class: ResourceClass) -> u64 {
        self.classes[class.index()]
    }

    /// The sum over every class, widened before addition so cross-class totals cannot overflow.
    pub fn total(&self) -> u128 {
        self.classes.iter().map(|&bytes| u128::from(bytes)).sum()
    }

    /// Each class with its bytes, in report order.
    pub fn classes(&self) -> impl Iterator<Item = (ResourceClass, u64)> + '_ {
        ResourceClass::ALL
            .into_iter()
            .map(|class| (class, self.get(class)))
    }

    /// The top owners, largest first, as `(name, bytes)`.
    pub fn owners(&self) -> &[(String, u64)] {
        &self.owners
    }
}

impl fmt::Display for CensusSnapshot {
    /// One line: `total=N texture=N mesh=N ... owners=name=N,...`, in bytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "total={}", self.total())?;
        for (class, bytes) in self.classes() {
            write!(f, " {}={bytes}", class.name())?;
        }
        if !self.owners.is_empty() {
            write!(f, " owners=")?;
            for (index, (owner, bytes)) in self.owners.iter().enumerate() {
                if index > 0 {
                    write!(f, ",")?;
                }
                write!(f, "{owner}={bytes}")?;
            }
        }
        Ok(())
    }
}

/// Keeps `bytes` counted under `class` and `owner` while it lives. Clones share one count: the
/// bytes release when the last clone drops.
pub struct CensusEntry {
    counters: Arc<Counters>,
    owners: Arc<std::sync::Mutex<Vec<(String, u64)>>>,
    /// Live clones of this entry, including itself.
    holds: Arc<AtomicU64>,
    class: ResourceClass,
    owner: Arc<str>,
    bytes: u64,
}

impl Clone for CensusEntry {
    fn clone(&self) -> Self {
        self.holds.fetch_add(1, Ordering::AcqRel);
        Self {
            counters: Arc::clone(&self.counters),
            owners: Arc::clone(&self.owners),
            holds: Arc::clone(&self.holds),
            class: self.class,
            owner: Arc::clone(&self.owner),
            bytes: self.bytes,
        }
    }
}

impl CensusEntry {
    pub fn class(&self) -> ResourceClass {
        self.class
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl fmt::Debug for CensusEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CensusEntry")
            .field("class", &self.class)
            .field("owner", &self.owner)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl Drop for CensusEntry {
    fn drop(&mut self) {
        // A cloned entry is a shared handle to one count; only the last clone releases it.
        if self.holds.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        self.counters[self.class.index()].fetch_sub(self.bytes, Ordering::Relaxed);
        if !self.owner.is_empty() && self.bytes != 0 {
            let mut owners = self
                .owners
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(at) = owners
                .iter()
                .position(|(name, _)| name.as_str() == self.owner.as_ref())
            {
                let held = owners[at].1.saturating_sub(self.bytes);
                if held == 0 {
                    owners.remove(at);
                } else {
                    owners[at].1 = held;
                }
            }
        }
    }
}

/// A GPU resource whose bytes stay counted until it drops.
#[derive(Debug)]
pub struct Tracked<T> {
    resource: T,
    entry: CensusEntry,
}

impl<T> Tracked<T> {
    pub fn new(resource: T, entry: CensusEntry) -> Self {
        Self { resource, entry }
    }

    pub fn entry(&self) -> &CensusEntry {
        &self.entry
    }

    /// A clone of the wrapped resource.
    pub fn resource(&self) -> T
    where
        T: Clone,
    {
        self.resource.clone()
    }
}

impl<T: Clone> Clone for Tracked<T> {
    fn clone(&self) -> Self {
        Self {
            resource: self.resource.clone(),
            entry: self.entry.clone(),
        }
    }
}

impl<T> std::ops::Deref for Tracked<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.resource
    }
}

#[cfg(test)]
#[path = "census/ledger_tests.rs"]
mod ledger_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(
        size: [u32; 3],
        format: wgpu::TextureFormat,
        mips: u32,
        dimension: wgpu::TextureDimension,
    ) -> wgpu::TextureDescriptor<'static> {
        wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: size[2],
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }
    }

    #[test]
    fn entries_count_until_they_drop() {
        let census = MemoryCensus::new();
        let mesh = census.track_owned(ResourceClass::Mesh, "mesh", 96);
        let page = census.track_owned(ResourceClass::TerrainPage, "page", 4096);
        let second = census.clone().track_owned(ResourceClass::Mesh, "mesh", 32);
        let snapshot = census.snapshot();
        assert_eq!(snapshot.get(ResourceClass::Mesh), 128);
        assert_eq!(snapshot.get(ResourceClass::TerrainPage), 4096);
        assert_eq!(snapshot.total(), 4224);
        drop((mesh, page));
        assert_eq!(census.snapshot().get(ResourceClass::Mesh), 32);
        drop(second);
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }

    #[test]
    fn exact_u64_max_census_total_displays_without_overflow() {
        let census = MemoryCensus::new();
        let _texture = census.track_owned(ResourceClass::Texture, "texture", u64::MAX);
        assert_eq!(
            census.snapshot().to_string(),
            "total=18446744073709551615 texture=18446744073709551615 mesh=0 instance=0 terrain_page=0 shadow_map=0 render_target=0 uniform=0 staging=0 owners=texture=18446744073709551615"
        );
        assert_eq!(
            census.snapshot().owners(),
            &[("texture".to_owned(), u64::MAX)]
        );
    }

    #[test]
    fn cross_class_u64_max_plus_one_total_displays_without_overflow() {
        let census = MemoryCensus::new();
        let _texture = census.track_owned(ResourceClass::Texture, "texture", u64::MAX);
        let _mesh = census.track_owned(ResourceClass::Mesh, "mesh", 1);
        assert_eq!(
            census.snapshot().to_string(),
            "total=18446744073709551616 texture=18446744073709551615 mesh=1 instance=0 terrain_page=0 shadow_map=0 render_target=0 uniform=0 staging=0 owners=texture=18446744073709551615,mesh=1"
        );
    }

    #[test]
    fn clones_of_one_authority_share_its_census() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let authority = crate::submission::SubmissionAuthority::new(gpu.queue.clone());
        let clone = authority.clone();
        let entry = clone
            .census()
            .track_owned(ResourceClass::Instance, "test", 48);
        assert_eq!(
            authority.census().snapshot().get(ResourceClass::Instance),
            48
        );
        let other = crate::submission::SubmissionAuthority::new(gpu.queue);
        assert_eq!(other.census().snapshot().total(), 0);
        drop(entry);
        assert_eq!(authority.census().snapshot().total(), 0);
    }

    #[test]
    fn the_report_line_names_every_class_in_order() {
        let census = MemoryCensus::new();
        let _shadow = census.track_owned(ResourceClass::ShadowMap, "shadow", 7);
        assert_eq!(
            census.snapshot().to_string(),
            "total=7 texture=0 mesh=0 instance=0 terrain_page=0 shadow_map=7 \
             render_target=0 uniform=0 staging=0 owners=shadow=7"
        );
    }

    #[test]
    fn texture_bytes_cover_mips_layers_volumes_blocks_and_depth_backing() {
        use wgpu::TextureDimension::{D2, D3};
        use wgpu::TextureFormat::{Bc1RgbaUnorm, Depth24PlusStencil8, Rgba8Unorm};
        // 8x4 with 3 mips: 32 + 8 + 2 texels, two layers, four bytes.
        assert_eq!(
            texture_backing_bytes(&descriptor([8, 4, 2], Rgba8Unorm, 3, D2)),
            42 * 2 * 4
        );
        // A volume halves its depth per mip: 4x4x4 + 2x2x2 + 1x1x1 texels.
        assert_eq!(
            texture_backing_bytes(&descriptor([4, 4, 4], Rgba8Unorm, 3, D3)),
            (64 + 8 + 1) * 4
        );
        // BC1 packs 4x4 texels into 8 bytes; an 8x8 base is four blocks, its 4x4 mip one.
        assert_eq!(
            texture_backing_bytes(&descriptor([8, 8, 1], Bc1RgbaUnorm, 2, D2)),
            (4 + 1) * 8
        );
        // Depth/stencil counts the promoted 8-byte backing, as admission does.
        let mut msaa = descriptor([4, 4, 1], Depth24PlusStencil8, 1, D2);
        msaa.sample_count = 4;
        assert_eq!(texture_backing_bytes(&msaa), 16 * 8 * 4);
    }

    #[test]
    fn created_resources_count_until_their_handles_drop() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        let vertices = census
            .create_buffer(
                &gpu.device,
                "mesh arena vertices",
                ResourceClass::Mesh,
                &wgpu::BufferDescriptor {
                    label: Some("census vertices"),
                    size: 256,
                    usage: wgpu::BufferUsages::VERTEX,
                    mapped_at_creation: false,
                },
            )
            .unwrap();
        let uniform = census
            .create_buffer_init(
                &gpu.device,
                "census uniform",
                ResourceClass::Uniform,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("census uniform"),
                    contents: &[0; 64],
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            )
            .unwrap();
        let target = descriptor(
            [16, 16, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureDimension::D2,
        );
        let target = census
            .create_texture(
                &gpu.device,
                "hdr post target",
                ResourceClass::RenderTarget,
                &target,
            )
            .unwrap();
        let snapshot = census.snapshot();
        assert_eq!(snapshot.get(ResourceClass::Mesh), vertices.size());
        assert_eq!(snapshot.get(ResourceClass::Uniform), 64);
        assert_eq!(snapshot.get(ResourceClass::RenderTarget), 16 * 16 * 4);
        assert_eq!(target.entry().bytes(), 1024);
        drop((vertices, uniform, target));
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }

    #[test]
    fn a_refused_create_makes_nothing_and_counts_nothing() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        census.set_device_local(crate::census::HEADROOM_BYTES + 1024);
        let target = descriptor(
            [64, 64, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureDimension::D2,
        );
        let refused = census
            .create_texture(
                &gpu.device,
                "hdr post target",
                ResourceClass::RenderTarget,
                &target,
            )
            .unwrap_err();
        assert_eq!(refused.owner, "hdr post target");
        assert_eq!(refused.class, ResourceClass::RenderTarget);
        assert_eq!(refused.bytes, 64 * 64 * 4);
        let refused = census
            .create_buffer(
                &gpu.device,
                "mesh arena vertices",
                ResourceClass::Mesh,
                &wgpu::BufferDescriptor {
                    label: Some("vertices"),
                    size: 2048,
                    usage: wgpu::BufferUsages::VERTEX,
                    mapped_at_creation: false,
                },
            )
            .unwrap_err();
        assert_eq!(refused.owner, "mesh arena vertices");
        let refused = census
            .create_buffer_init(
                &gpu.device,
                "post uniform",
                ResourceClass::Uniform,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("uniform"),
                    contents: &[0; 2048],
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            )
            .unwrap_err();
        assert_eq!(refused.owner, "post uniform");
        assert_eq!(census.snapshot(), CensusSnapshot::default());
        assert_eq!(census.free(), Some(1024), "refusals hold nothing");
    }

    #[test]
    fn created_resources_count_under_their_class_and_owner_until_they_drop() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        let vertices = census
            .create_buffer(
                &gpu.device,
                "mesh arena vertices",
                ResourceClass::Mesh,
                &wgpu::BufferDescriptor {
                    label: Some("vertices"),
                    size: 256,
                    usage: wgpu::BufferUsages::VERTEX,
                    mapped_at_creation: false,
                },
            )
            .unwrap();
        let target = descriptor(
            [16, 16, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureDimension::D2,
        );
        let target = census
            .create_texture(
                &gpu.device,
                "hdr post target",
                ResourceClass::RenderTarget,
                &target,
            )
            .unwrap();
        let snapshot = census.snapshot();
        assert_eq!(snapshot.get(ResourceClass::Mesh), 256);
        assert_eq!(snapshot.get(ResourceClass::RenderTarget), 1024);
        assert_eq!(
            snapshot.owners(),
            &[
                ("hdr post target".to_owned(), 1024),
                ("mesh arena vertices".to_owned(), 256),
            ]
        );
        assert!(snapshot.to_string().contains("owners="));
        drop(target);
        assert_eq!(
            census.snapshot().owners(),
            &[("mesh arena vertices".to_owned(), 256)]
        );
        drop(vertices);
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }

    #[test]
    fn reserved_creates_skip_admission_and_count() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        census.set_device_local(crate::census::HEADROOM_BYTES);
        assert_eq!(census.free(), Some(0));
        let target = descriptor(
            [16, 16, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureDimension::D2,
        );
        let made = census
            .create_texture_reserved(
                &gpu.device,
                "renderer generation",
                ResourceClass::RenderTarget,
                &target,
            )
            .unwrap();
        assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 1024);
        let buffer = census
            .create_buffer_reserved(
                &gpu.device,
                "renderer generation",
                ResourceClass::Uniform,
                &wgpu::BufferDescriptor {
                    label: Some("uniform"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM,
                    mapped_at_creation: false,
                },
            )
            .unwrap();
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 64);
        drop((made, buffer));
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }

    #[test]
    fn census_staging_buffer_counts_at_zero_free_and_releases_on_drop() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        census.set_device_local(crate::census::HEADROOM_BYTES);
        assert_eq!(census.free(), Some(0));
        let descriptor = wgpu::BufferDescriptor {
            label: Some("frame upload staging"),
            size: 256,
            usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        };
        let staged = census.create_staging_buffer(&gpu.device, "frame upload staging", &descriptor);
        assert_eq!(staged.size(), 256);
        let snapshot = census.snapshot();
        assert_eq!(snapshot.get(ResourceClass::Staging), 256);
        assert_eq!(
            snapshot.owners(),
            &[("frame upload staging".to_owned(), 256)]
        );
        drop(staged);
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }

    /// A texture created elsewhere counts the same bytes its descriptor would, mips included.
    #[test]
    fn a_tracked_texture_counts_what_its_descriptor_would() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        let descriptor = descriptor(
            [32, 8, 3],
            wgpu::TextureFormat::Rgba16Float,
            4,
            wgpu::TextureDimension::D2,
        );
        let texture = gpu.device.create_texture(&descriptor);
        assert_eq!(texture_bytes(&texture), texture_backing_bytes(&descriptor));
        let tracked = census.track_texture(ResourceClass::Texture, "materials", texture);
        // Mips 32x8, 16x4, 8x2 and 4x1, three layers, 8 bytes a texel.
        assert_eq!(tracked.entry().bytes(), (256 + 64 + 16 + 4) * 3 * 8);
        assert_eq!(
            census.snapshot().get(ResourceClass::Texture),
            tracked.entry().bytes()
        );
        drop(tracked);
        assert_eq!(census.snapshot(), CensusSnapshot::default());
    }
}
