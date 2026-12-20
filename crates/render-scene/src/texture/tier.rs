//! Texture tiers (GitHub #376 step 3): dropping the top levels of a scene texture's explicit mip
//! chain at upload, so the resident textures fit a share of the adapter's device-local memory.
//!
//! A tier is a slice of the prepared chain, with no resampling. Each eligible texture uses
//! its deepest legal base at or below the shared request. The chooser tries the smallest request first.
use super::PreparedTexture;

/// The minimum width and height a tier may leave after dropping levels.
const MIN_BASE: u32 = 4;

/// Host policy for texture tiers. Without one, every texture uploads its authored chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureTierPolicy {
    /// Share of device-local memory, in millionths, that resident GPU memory may use: the
    /// eligible textures' kept bytes plus everything else already resident.
    pub budget_fraction_micro: u32,
    /// The most top levels any texture may lose.
    pub max_dropped_levels: u8,
}

/// The chosen tier, as the statistics report it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TierChoice {
    /// Shared request: the maximum number of top levels any eligible texture may drop.
    pub dropped_levels: u8,
    /// Backing bytes of the eligible textures with the authored chains.
    pub authored_bytes: u64,
    /// Backing bytes of the eligible textures as uploaded.
    pub kept_bytes: u64,
    /// `false` when even the maximum exceeds the budget; the maximum is uploaded then.
    pub fits: bool,
    /// The policy's share of device-local memory; zero without a policy or a known size.
    pub budget_bytes: u64,
    /// Resident and planned bytes outside the eligible textures that the choice counted,
    /// clamped to `u64::MAX`.
    pub other_bytes: u64,
}

impl TierChoice {
    /// Bytes the tier saves against the authored chains.
    #[must_use]
    pub const fn saved_bytes(&self) -> u64 {
        self.authored_bytes.saturating_sub(self.kept_bytes)
    }
}

impl PreparedTexture<'_> {
    /// Deepest legal base index. Shallower indices may be unaligned.
    #[must_use]
    pub fn droppable_levels(&self) -> u8 {
        u8::try_from(self.effective_drop(u8::MAX)).unwrap_or(u8::MAX)
    }

    fn effective_drop(&self, cap: u8) -> usize {
        let last = usize::from(cap).min(self.mips.len().saturating_sub(1));
        if last == 0 || self.cube.is_some() {
            return 0;
        }
        let (block_width, block_height) = self.format.block_dimensions();
        let aligned = |width: u32, height: u32| {
            width.is_multiple_of(block_width) && height.is_multiple_of(block_height)
        };
        // Leave an invalid authored base intact so upload validation still rejects it.
        if !aligned(self.width, self.height) {
            return 0;
        }
        (1..=last)
            .rev()
            .find(|&index| {
                let mip = &self.mips[index];
                mip.width >= MIN_BASE && mip.height >= MIN_BASE && aligned(mip.width, mip.height)
            })
            .unwrap_or(0)
    }

    /// This texture with the greatest legal number of top levels up to `levels` removed.
    #[must_use]
    pub fn without_top_levels(mut self, levels: u8) -> Self {
        let levels = self.effective_drop(levels);
        if levels == 0 {
            return self;
        }
        self.mips.drain(..levels);
        self.width = self.mips[0].width;
        self.height = self.mips[0].height;
        self
    }

    /// Backing bytes this texture occupies after dropping up to `levels` top levels, with the
    /// census's own arithmetic, so a choice and the census agree.
    #[must_use]
    pub fn tier_bytes(&self, levels: u8) -> u64 {
        if self.cube.is_some() {
            return self.payload_bytes();
        }
        let tier = self.clone().without_top_levels(levels);
        let mip_level_count = u32::try_from(tier.mips.len()).unwrap_or(u32::MAX);
        worldrunner_render_gpu::census::texture_backing_bytes(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: tier.width,
                height: tier.height,
                depth_or_array_layers: 1,
            },
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: tier.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }
}

impl super::OwnedPreparedTexture {
    /// Drops the greatest legal number of top levels up to `levels` in place, freeing their
    /// bytes under the same rules as [`PreparedTexture::without_top_levels`].
    pub fn drop_top_levels(&mut self, levels: u8) {
        let levels = self.as_prepared().effective_drop(levels);
        if levels == 0 {
            return;
        }
        self.mips.drain(..levels);
        self.width = self.mips[0].width;
        self.height = self.mips[0].height;
    }
}

/// The smallest shared drop request whose kept bytes across eligible textures plus
/// `other_resident` fit the policy's share of `device_local`. The computed budget is clamped to
/// `u64::MAX`; larger resident totals cannot fit it. Without a policy or a known device-local
/// size, nothing is dropped.
#[must_use]
pub fn choose(
    policy: Option<TextureTierPolicy>,
    device_local: Option<u64>,
    other_resident: u128,
    eligible: &[PreparedTexture<'_>],
) -> TierChoice {
    let bytes = |levels: u8| eligible.iter().map(|t| t.tier_bytes(levels)).sum::<u64>();
    let authored_bytes = bytes(0);
    let other_bytes = u64::try_from(other_resident).unwrap_or(u64::MAX);
    let choice = |dropped_levels: u8, fits: bool, budget: u128| TierChoice {
        dropped_levels,
        authored_bytes,
        kept_bytes: bytes(dropped_levels),
        fits,
        budget_bytes: u64::try_from(budget).unwrap_or(u64::MAX),
        other_bytes,
    };
    let (Some(policy), Some(device_local)) = (policy, device_local) else {
        return choice(0, true, 0);
    };
    let budget = u128::from(device_local) * u128::from(policy.budget_fraction_micro) / 1_000_000;
    let budget = budget.min(u128::from(u64::MAX));
    (0..=policy.max_dropped_levels)
        .find(|&levels| {
            budget
                .checked_sub(other_resident)
                .is_some_and(|remaining| u128::from(bytes(levels)) <= remaining)
        })
        .map_or_else(
            || choice(policy.max_dropped_levels, false, budget),
            |levels| choice(levels, true, budget),
        )
}

#[cfg(test)]
#[path = "tier_tests.rs"]
mod tests;
