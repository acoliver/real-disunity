use super::GltfError;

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
    pub max_vertices: usize,
    pub max_indices: usize,
}

impl Default for GltfLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_texture_bytes: DEFAULT_MAX_TEXTURE_BYTES,
            max_vertices: DEFAULT_MAX_VERTICES,
            max_indices: DEFAULT_MAX_INDICES,
        }
    }
}

pub(super) const INPUT_BYTES: &str = "input bytes";
pub(super) const TEXTURE_BYTES: &str = "decoded texture bytes";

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
}

impl GeometryBudget {
    pub(super) fn new(limits: GltfLimits) -> Self {
        Self {
            vertices: Budget::new("vertices", limits.max_vertices),
            indices: Budget::new("indices", limits.max_indices),
        }
    }
}
