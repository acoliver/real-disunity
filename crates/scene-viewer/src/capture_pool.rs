use crate::{CaptureRequestError, RetainedCaptureRecipe, ViewerError};

/// Display and scene products may come from different textures on an upscaled frame.
#[derive(Clone, Copy)]
pub(crate) struct CaptureExtents {
    pub output: [u32; 2],
    pub scene: [u32; 2],
}

impl From<[u32; 2]> for CaptureExtents {
    fn from(size: [u32; 2]) -> Self {
        Self {
            output: size,
            scene: size,
        }
    }
}

/// Retained recipe storage policy, fixed for the host. Derived capacity is based on
/// the declared recipes and initial settings, then follows the published scene's
/// effective sample count and ambient occlusion format. Actual requests still obey
/// their recipe byte limits and the pool capacity.
#[derive(Clone, Debug, PartialEq)]
pub enum CapturePoolPolicy {
    /// Positive byte capacity. The default is 256 MiB.
    Fixed(u64),
    /// Capacity for the largest declared recipe at `max_extent`, plus rounded and
    /// capped headroom. Recipe byte limits apply to actual requests; declarations
    /// describe individual requests, not concurrent reservations.
    Derived {
        recipes: Vec<RetainedCaptureRecipe>,
        /// Nonzero maximum physical surface extent used for sizing and queued reservations.
        max_extent: [u32; 2],
        headroom_bytes: u64,
        granularity_bytes: u64,
        cap_bytes: Option<u64>,
    },
}

impl Default for CapturePoolPolicy {
    fn default() -> Self {
        Self::Fixed(256 * 1024 * 1024)
    }
}

impl CapturePoolPolicy {
    pub(crate) fn validate(&self) -> Result<(), ViewerError> {
        match self {
            Self::Fixed(0) => Err(ViewerError::InvalidOptions("capture pool must be positive")),
            Self::Derived {
                recipes,
                max_extent,
                granularity_bytes,
                cap_bytes,
                ..
            } if recipes.is_empty()
                || max_extent.contains(&0)
                || *granularity_bytes == 0
                || *cap_bytes == Some(0) =>
            {
                Err(ViewerError::InvalidOptions(
                    "derived capture pool needs recipes, nonzero maximum extent, positive granularity and a positive cap",
                ))
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn reservation_bytes(
        &self,
        recipe: &RetainedCaptureRecipe,
        extents: CaptureExtents,
        limit: u64,
        reserved: u64,
    ) -> Result<u64, CaptureRequestError> {
        let current = recipe.storage_bytes(extents)?;
        let reservation = match self {
            Self::Fixed(_) => current,
            Self::Derived { max_extent, .. } => {
                current.max(recipe.storage_requirement(*max_extent)?)
            }
        };
        RetainedCaptureRecipe::pool_reservation_bytes(reservation, limit, reserved)
    }

    pub(crate) fn effective_bytes(
        &self,
        samples: u32,
        ao_format: wgpu::TextureFormat,
    ) -> Result<u64, CaptureRequestError> {
        let (recipes, size, headroom_bytes, granularity_bytes, cap_bytes) = match self {
            Self::Fixed(bytes) => return Ok(*bytes),
            Self::Derived {
                recipes,
                max_extent,
                headroom_bytes,
                granularity_bytes,
                cap_bytes,
            } => (
                recipes,
                *max_extent,
                *headroom_bytes,
                *granularity_bytes,
                *cap_bytes,
            ),
        };
        let mut required = 0;
        for recipe in recipes {
            let mut recipe = recipe.clone();
            recipe.frame_samples = samples;
            recipe.ao_format = ao_format;
            required = required.max(recipe.storage_requirement(size)?);
        }
        if granularity_bytes == 0 {
            return Err(CaptureRequestError::InvalidRecipe);
        }
        let rounded = required
            .checked_add(headroom_bytes)
            .and_then(|bytes| bytes.checked_next_multiple_of(granularity_bytes))
            .ok_or(CaptureRequestError::InvalidRecipe)?;
        Ok(cap_bytes.map_or(rounded, |cap| rounded.min(cap)))
    }
}
