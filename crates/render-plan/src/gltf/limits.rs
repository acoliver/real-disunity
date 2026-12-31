use super::GltfError;

/// Hard ceiling for encoded JSON, including padding: 64 MiB.
pub const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
/// Hard ceiling for the JSON tree and typed records: 1,800,000 counted items.
pub const MAX_JSON_ITEMS: usize = 1_800_000;
/// Hard ceiling for JSON containers, within the JSON parser recursion limit.
pub const MAX_JSON_DEPTH: usize = 127;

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
    /// Top-level node records (80,000), subject to the JSON budgets.
    pub max_nodes: usize,
    /// Total `EXT_mesh_gpu_instancing` placements across nodes, including orphans (100,000).
    pub max_mesh_instances: usize,
    /// Mesh defaults plus distinct node overrides (50,000).
    pub max_meshes: usize,
    /// Primitives summed across all meshes (100,000).
    pub max_primitives: usize,
    /// Logical XYZ delta rows across all target streams and distinct poses (12 million).
    pub max_morph_deltas: usize,
    /// Top-level accessor records (75,000), subject to the JSON budgets.
    pub max_accessors: usize,
    /// Total sparse replacements across all accessors, including unused ones (12 million).
    pub max_sparse_entries: usize,
    /// Top-level material records (25,000).
    pub max_materials: usize,
    /// Authored material variant names (8,192).
    pub max_variants: usize,
    /// Variant-to-material references summed over all primitives (100,000).
    pub max_variant_bindings: usize,
    /// Top-level image records (8,192).
    pub max_images: usize,
    /// Top-level texture records (16,384).
    pub max_textures: usize,
    /// Top-level buffer records (default one). Raising this above one has no effect:
    /// multiple buffers are unsupported.
    pub max_buffers: usize,
    /// Top-level buffer view records (100,000), subject to the JSON budgets.
    pub max_buffer_views: usize,
    /// Top-level sampler records (16,384).
    pub max_samplers: usize,
    /// Top-level scene records (8,192).
    pub max_scenes: usize,
    /// Top-level camera records (8,192).
    pub max_cameras: usize,
    /// Punctual light definitions, including unreferenced lights (8,192).
    pub max_lights: usize,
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
            max_nodes: 80_000,
            max_mesh_instances: 100_000,
            max_meshes: 50_000,
            max_primitives: 100_000,
            max_morph_deltas: 12_000_000,
            max_accessors: 75_000,
            max_sparse_entries: 12_000_000,
            max_materials: 25_000,
            max_variants: 8_192,
            max_variant_bindings: 100_000,
            max_images: 8_192,
            max_textures: 16_384,
            max_buffers: 1,
            max_buffer_views: 100_000,
            max_samplers: 16_384,
            max_scenes: 8_192,
            max_cameras: 8_192,
            max_lights: 8_192,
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
    pub(super) morph_deltas: Budget,
    pub(super) indices: Budget,
    pub(super) primitives: Budget,
    pub(super) variant_bindings: Budget,
}

impl GeometryBudget {
    pub(super) fn new(limits: GltfLimits) -> Self {
        Self {
            morph_deltas: Budget::new("morph deltas", limits.max_morph_deltas),
            vertices: Budget::new("vertices", limits.max_vertices),
            indices: Budget::new("indices", limits.max_indices),
            primitives: Budget::new("primitives", limits.max_primitives),
            variant_bindings: Budget::new("variant bindings", limits.max_variant_bindings),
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
            assert!(
                buffer.len() < count,
                "validated and loader-generated streams yield at most their declared count"
            );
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
            assert!(
                buffer.len() < count,
                "validated and loader-generated streams yield at most their declared count"
            );
            buffer.push(item?);
        }
        Ok(buffer)
    }
}
