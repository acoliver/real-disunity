use super::{AllocationSet, RendererConfiguration};
use crate::water::planning::{DepthWrites, SnapshotRequest};

pub(super) fn reservation(settings: &RendererConfiguration) -> SnapshotRequest {
    let stock_water = !settings.water.is_empty() && !settings.game_passes.stock_replacement().water;
    let reflections = stock_reflections(settings);
    let game = crate::water::planning::snapshot_request(
        &settings.game_passes.snapshot_reads().resources(),
    );
    let stock = crate::water::planning::stock_snapshot_request(
        reflections,
        stock_water,
        settings.needs_before_alpha_depth(),
    );
    stock.union(game).union(SnapshotRequest {
        depths: DepthWrites {
            post_water: settings.ui_depth,
            ..DepthWrites::default()
        },
        ..SnapshotRequest::default()
    })
}

pub(super) fn stock_reflections(settings: &RendererConfiguration) -> bool {
    settings.ssr.is_some_and(|ssr| ssr.enabled)
        && !settings.game_passes.stock_replacement().reflections
}

pub(super) fn allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let request = reservation(settings);
    if !settings.water.is_empty() || request.any() {
        bank_allocations(settings, set, request);
        if !settings.water.is_empty() {
            water_allocations(settings, set);
        }
        if !settings.game_passes.stock_replacement().water {
            for water in &settings.water {
                crate::water::allocations(water, set);
            }
        }
    }
    if request.depths.before_alpha {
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
    request: SnapshotRequest,
) {
    let [w, h] = settings.frame.size;
    set.texture(
        "snapshot color",
        [w, h, 1],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        3,
    );
    if request.depths.linear {
        set.texture(
            "snapshot depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if request.depths.post_water {
        set.texture(
            "snapshot post-water depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if request.device.opaque {
        set.texture(
            "snapshot device depths",
            [w, h, 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            3,
        );
    }
    if request.device.post_water {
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
