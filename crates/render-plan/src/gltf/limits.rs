use gltf::json;

use super::GltfError;

/// Hard ceiling for encoded JSON, including padding: 64 MiB.
pub const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
/// Hard ceiling for the JSON tree and typed records: 700,000 counted items.
pub const MAX_JSON_ITEMS: usize = 700_000;
/// Hard ceiling for JSON containers, within the JSON parser recursion limit.
pub const MAX_JSON_DEPTH: usize = 127;

// Each non-root record costs at least two scanner items: its value and the
// containing member or array entry. Charge the root separately. The DOM term
// includes Value storage; 96 bytes per item estimates map links, key headers
// and spare container capacity. Encoded bytes estimate string payloads separately.
const JSON_DOM_OVERHEAD_PER_ITEM: usize = 96;
const JSON_RECORD_BYTES: usize = 1_024;
const MAX_JSON_RECORDS: usize = MAX_JSON_ITEMS / 2 + 1;
const JSON_MEMORY_ESTIMATE: usize = MAX_JSON_BYTES
    + MAX_JSON_ITEMS * (size_of::<serde_json::Value>() + JSON_DOM_OVERHEAD_PER_ITEM)
    + MAX_JSON_RECORDS * JSON_RECORD_BYTES;
const _: () = assert!(JSON_MEMORY_ESTIMATE < (i32::MAX as usize) / 4);
const _: () = assert!(
    size_of::<json::Material>() + size_of::<super::material_factors::StockPrecision<Option<f64>>>()
        <= JSON_RECORD_BYTES
);

macro_rules! check_json_record_sizes {
    ($($record:ty),+ $(,)?) => {
        $(const _: () = assert!(size_of::<$record>() <= JSON_RECORD_BYTES);)+
    };
}

check_json_record_sizes!(
    json::Root,
    json::Accessor,
    json::Animation,
    json::animation::Channel,
    json::animation::Sampler,
    json::Buffer,
    json::buffer::View,
    json::Camera,
    json::Image,
    json::Material,
    json::Mesh,
    json::mesh::Primitive,
    json::mesh::MorphTarget,
    json::Node,
    json::Scene,
    json::Skin,
    json::Texture,
    json::texture::Sampler,
);

pub(super) fn check_json_ceilings(limits: GltfLimits) -> Result<(), GltfError> {
    for (resource, requested, ceiling) in [
        ("JSON bytes", limits.max_json_bytes, MAX_JSON_BYTES),
        ("JSON items", limits.max_json_items, MAX_JSON_ITEMS),
        ("JSON nesting depth", limits.max_json_depth, MAX_JSON_DEPTH),
    ] {
        if requested > ceiling {
            return Err(GltfError::InvalidLimits {
                resource,
                requested,
                ceiling,
            });
        }
    }
    Ok(())
}

/// Default maximum encoded GLB size: 256 MiB.
pub const DEFAULT_MAX_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Default cumulative RGBA8 decode budget, including mips: 512 MiB.
pub const DEFAULT_MAX_TEXTURE_BYTES: usize = 512 * 1024 * 1024;
/// Default maximum vertices across primitives, including splits: four million.
pub const DEFAULT_MAX_VERTICES: usize = 4_000_000;
/// Default maximum explicit or generated indices across primitives: twelve million.
pub const DEFAULT_MAX_INDICES: usize = 12_000_000;

/// Resource ceilings for one load. A source image is charged once per colour
/// space, even if its resulting mip chain deduplicates with another image.
#[derive(Clone, Copy, Debug)]
pub struct GltfLimits {
    pub max_input_bytes: usize,
    pub max_texture_bytes: usize,
    /// Estimated peak decoder buffers for one image, separate from the mip chains (256 MiB).
    /// This does not account for JPEG decoder worker thread stacks.
    pub max_image_scratch_bytes: usize,
    /// Encoded JSON chunk, including padding (32 MiB by default, at most [`MAX_JSON_BYTES`]).
    pub max_json_bytes: usize,
    /// Nested JSON containers including the root (64, at most [`MAX_JSON_DEPTH`]).
    pub max_json_depth: usize,
    /// Total JSON values plus array entries and object members (at most [`MAX_JSON_ITEMS`], the default).
    pub max_json_items: usize,
    /// Top-level node records (100,000).
    pub max_nodes: usize,
    /// Top-level mesh records (50,000).
    pub max_meshes: usize,
    /// Primitives summed across all meshes (100,000).
    pub max_primitives: usize,
    /// Top-level accessor records (500,000).
    pub max_accessors: usize,
    /// Top-level material records (25,000).
    pub max_materials: usize,
    /// Top-level image records (8,192).
    pub max_images: usize,
    /// Top-level texture records (16,384).
    pub max_textures: usize,
    /// Top-level buffer records (default one). Raising this above one has no effect:
    /// multiple buffers are unsupported.
    pub max_buffers: usize,
    /// Top-level buffer view records (500,000).
    pub max_buffer_views: usize,
    /// Top-level sampler records (16,384).
    pub max_samplers: usize,
    /// Top-level scene records (8,192).
    pub max_scenes: usize,
    /// Top-level camera records (8,192).
    pub max_cameras: usize,
    /// Top-level skin records (8,192); skinning is unsupported.
    pub max_skins: usize,
    /// Top-level animation records (8,192); animation is unsupported.
    pub max_animations: usize,
    pub max_vertices: usize,
    pub max_indices: usize,
}

impl Default for GltfLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_texture_bytes: DEFAULT_MAX_TEXTURE_BYTES,
            max_image_scratch_bytes: 256 * 1024 * 1024,
            max_json_bytes: 32 * 1024 * 1024,
            max_json_depth: 64,
            max_json_items: MAX_JSON_ITEMS,
            max_nodes: 100_000,
            max_meshes: 50_000,
            max_primitives: 100_000,
            max_accessors: 500_000,
            max_materials: 25_000,
            max_images: 8_192,
            max_textures: 16_384,
            max_buffers: 1,
            max_buffer_views: 500_000,
            max_samplers: 16_384,
            max_scenes: 8_192,
            max_cameras: 8_192,
            max_skins: 8_192,
            max_animations: 8_192,
            max_vertices: DEFAULT_MAX_VERTICES,
            max_indices: DEFAULT_MAX_INDICES,
        }
    }
}

pub(super) const INPUT_BYTES: &str = "input bytes";
pub(super) const TEXTURE_BYTES: &str = "decoded texture bytes";
pub(super) const IMAGE_SCRATCH_BYTES: &str = "image scratch bytes";

pub(super) fn check_limit(
    resource: &'static str,
    amount: usize,
    limit: usize,
) -> Result<(), GltfError> {
    if amount > limit {
        return Err(GltfError::Limit { resource, limit });
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    resource: &'static str,
    limit: usize,
    used: usize,
}

impl Budget {
    pub(super) fn new(resource: &'static str, limit: usize) -> Self {
        Self {
            resource,
            limit,
            used: 0,
        }
    }

    pub(super) fn charge(&mut self, amount: usize) -> Result<(), GltfError> {
        self.used = self
            .used
            .checked_add(amount)
            .filter(|&total| total <= self.limit)
            .ok_or_else(|| self.error())?;
        Ok(())
    }

    pub(super) fn release(&mut self, amount: usize) {
        self.used -= amount;
    }

    pub(super) fn remaining(&self) -> usize {
        self.limit - self.used
    }

    pub(super) fn allocation_error(&self) -> GltfError {
        GltfError::Allocation {
            resource: self.resource,
        }
    }

    pub(super) fn error(&self) -> GltfError {
        GltfError::Limit {
            resource: self.resource,
            limit: self.limit,
        }
    }
}

pub(super) struct GeometryBudget {
    pub(super) vertices: Budget,
    pub(super) indices: Budget,
    pub(super) primitives: Budget,
}

impl GeometryBudget {
    pub(super) fn new(limits: GltfLimits) -> Self {
        Self {
            vertices: Budget::new("vertices", limits.max_vertices),
            indices: Budget::new("indices", limits.max_indices),
            primitives: Budget::new("primitives", limits.max_primitives),
        }
    }
}

fn reserve<T>(
    buffer: &mut Vec<T>,
    additional: usize,
    resource: &'static str,
    limit: usize,
) -> Result<(), GltfError> {
    let error = || GltfError::Limit { resource, limit };
    buffer
        .len()
        .checked_add(additional)
        .filter(|&len| len <= limit)
        .and_then(|len| len.checked_mul(std::mem::size_of::<T>()))
        .filter(|&bytes| isize::try_from(bytes).is_ok())
        .ok_or_else(error)?;
    buffer
        .try_reserve_exact(additional)
        .map_err(|_| GltfError::Allocation { resource })
}

impl Budget {
    pub(super) fn capacity<T>(&self, count: usize) -> Result<Vec<T>, GltfError> {
        let mut buffer = Vec::new();
        self.reserve(&mut buffer, count)?;
        Ok(buffer)
    }

    pub(super) fn reserve<T>(
        &self,
        buffer: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), GltfError> {
        reserve(buffer, additional, self.resource, self.limit)
    }

    pub(super) fn collect<T>(
        &self,
        count: usize,
        items: impl IntoIterator<Item = T>,
    ) -> Result<Vec<T>, GltfError> {
        let mut buffer = self.capacity(count)?;
        for item in items {
            if buffer.len() == count {
                return Err(GltfError::invalid("stream exceeds its declared count"));
            }
            buffer.push(item);
        }
        Ok(buffer)
    }

    pub(super) fn try_collect<T>(
        &self,
        count: usize,
        items: impl IntoIterator<Item = Result<T, GltfError>>,
    ) -> Result<Vec<T>, GltfError> {
        let mut buffer = self.capacity(count)?;
        for item in items {
            if buffer.len() == count {
                return Err(GltfError::invalid("stream exceeds its declared count"));
            }
            buffer.push(item?);
        }
        Ok(buffer)
    }
}
