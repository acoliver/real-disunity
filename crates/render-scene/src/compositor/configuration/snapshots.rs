use super::{AllocationSet, RendererConfiguration};
use crate::compositor::{PostWaterDepth, SnapshotReads};

/// The opaque depth snapshots of a frame's bank. With water, the bank holds the depths that the
/// stock passes write and that the game reads, and no others. Without water, both are allocated
/// as they always were, because the bank also serves the snapshots that a game reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DepthSnapshots {
    pub linear: bool,
    pub post_water: bool,
}

pub(super) fn depth_snapshots(settings: &RendererConfiguration) -> DepthSnapshots {
    if settings.water.is_empty() {
        return DepthSnapshots {
            linear: true,
            post_water: true,
        };
    }
    let replaced = settings.game_passes.stock_replacement();
    let game = settings.game_passes.snapshot_reads();
    let stock_water = !replaced.water;
    let stock_reflections = stock_reflections(settings);
    DepthSnapshots {
        linear: stock_water || stock_reflections || game.linear_depth || game.device_depth,
        post_water: stock_water
            || stock_reflections
            || game.post_water_depth != PostWaterDepth::Unread
            || settings.ui_depth
            || settings.needs_before_alpha_depth(),
    }
}

/// Whether the stock screen-space reflections are planned: enabled, and not drawn by a game.
pub(super) fn stock_reflections(settings: &RendererConfiguration) -> bool {
    settings.ssr.is_some_and(|ssr| ssr.enabled)
        && !settings.game_passes.stock_replacement().reflections
}

pub(super) fn allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let game = settings.game_passes.snapshot_reads();
    if settings.ui_depth || !settings.water.is_empty() || stock_reflections(settings) || game.any()
    {
        bank_allocations(settings, set, game);
        if !settings.water.is_empty() {
            water_allocations(settings, set);
        }
        for water in &settings.water {
            crate::water::allocations(water, set);
        }
    }
    if settings.needs_before_alpha_depth() {
        let [w, h] = settings.frame.size;
        set.texture(
            "reflection depth before mesh alpha",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if settings.ui_depth {
        set.buffer("annotation depth reconstruction", 80, 3);
    }
}

/// The snapshot bank of a frame: its colour, the depths its passes write and the game reads, and
/// the uniforms and staging that feed the snapshot passes.
fn bank_allocations(
    settings: &RendererConfiguration,
    set: &mut AllocationSet,
    game: SnapshotReads,
) {
    let [w, h] = settings.frame.size;
    set.texture(
        "snapshot color",
        [w, h, 1],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        3,
    );
    let depths = depth_snapshots(settings);
    if depths.linear {
        set.texture(
            "snapshot depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if depths.post_water {
        set.texture(
            "snapshot post-water depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if game.device_depth {
        set.texture(
            "snapshot device depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if game.post_water_depth == PostWaterDepth::LinearAndDevice {
        set.texture(
            "snapshot post-water device depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    set.buffer("snapshot uniforms", 304, 3);
    set.buffer("snapshot staging", 192, 3);
}

/// The water receivers, which only the stock passes read, and the environment that water lends.
fn water_allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let [w, h] = settings.frame.size;
    if !settings.game_passes.stock_replacement().water {
        set.texture(
            "water receivers",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, settings.frame.samples],
            9,
        );
    }
    set.texture(
        "empty water environment",
        [1, 1, 6],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        1,
    );
    set.texture(
        "empty water BRDF",
        [1, 1, 1],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        1,
    );
}
