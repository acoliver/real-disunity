//! Stock post storage declarations, independent of GPU allocation.

use crate::{FrameConfig, HdrPostSettings};
use worldrunner_render_gpu::configuration::AllocationSet;

/// Worst-case reservation for three dynamically active contour slots. The scene compositor builds
/// contours through `ToneMapOutput`, whose tone pass writes the display input on the post grid
/// (`HdrPostSettings::post_extent`); the remaining buffers are per slot. No resources are
/// allocated here; inactive slots retain none of this storage.
pub fn contour_allocations(config: FrameConfig, settings: HdrPostSettings) -> AllocationSet {
    let mut set = AllocationSet::default();
    let [w, h] = settings.post_extent(config);
    set.texture(
        "contour display input",
        [w, h, 1],
        wgpu::TextureFormat::Rgba32Float,
        [1, 1],
        3,
    );
    set.buffer("contour styles", 96 * 256, 3);
    set.buffer("contour frame", 32, 3);
    set.buffer("contour frame staging", 32, 3);
    set.buffer("fixed contour output exposure binding", 16, 3);
    set.counted_at_creation()
}

pub fn target_allocations(config: FrameConfig, velocity: bool) -> AllocationSet {
    let mut set = AllocationSet::default();
    let [w, h] = config.size;
    set.texture("resolved color", [w, h, 1], config.format, [1, 1], 1);
    if config.samples > 1 {
        set.texture(
            "multisampled color",
            [w, h, 1],
            config.format,
            [1, config.samples],
            1,
        );
    }
    set.texture(
        "depth",
        [w, h, 1],
        wgpu::TextureFormat::Depth32Float,
        [1, config.samples],
        1,
    );
    if velocity {
        set.texture(
            "frame velocity",
            [w, h, 1],
            crate::VELOCITY_FORMAT,
            [1, config.samples],
            1,
        );
    }
    set.counted_at_creation()
}
pub fn post_allocations(config: FrameConfig, settings: HdrPostSettings) -> AllocationSet {
    let mut set = AllocationSet::default();
    if !settings.enabled() {
        return set;
    }
    // These buffers are retained by the factory across replacement.
    set.extend(exposure_allocations());
    set.buffer("exposure staging", 16, 3);
    if settings.adaptive.is_some() {
        set.buffer("histograms", 1024, 3);
    }
    gaussian_allocations(&mut set, config, &settings);
    tent_allocations(&mut set, config, &settings);
    let upscale = settings.upscale.filter(|_| {
        config.size != config.output_extent() && !settings.reconstructs_temporally(config)
    });
    display_input_allocations(&mut set, config, &settings);
    taa_allocations(&mut set, config, &settings);
    smaa_allocations(&mut set, config, &settings);
    taa_frame_allocations(&mut set, config, &settings);
    if settings.resolve.active_cmaa2().is_some() {
        crate::cmaa2_gpu::allocations(&mut set, settings.post_extent(config));
    }
    if settings.sharpen.is_some() {
        // Sharpening is one more stage between tone mapping and the output, so it adds one
        // intermediate: the stage before it can no longer write the output.
        let [w, h] = settings.post_extent(config);
        set.texture(
            "CAS input",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            3,
        );
    }
    if upscale.is_some_and(|settings| settings.sharpness.is_some()) {
        let [w, h] = config.output_extent();
        set.texture(
            "RCAS input",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            3,
        );
    }
    set.counted_at_creation()
}

/// The SMAA lookups and intermediates, which each slot's stage set makes for itself.
pub(crate) fn smaa_allocations(
    set: &mut AllocationSet,
    config: FrameConfig,
    settings: &HdrPostSettings,
) {
    let Some(smaa) = settings.resolve.active_smaa() else {
        return;
    };
    set.buffer(
        "SMAA area lookup",
        crate::smaa_lut::area_texture(smaa.max_search_steps_diag.is_some()).len() as u64,
        3,
    );
    set.buffer(
        "SMAA search lookup",
        crate::smaa_lut::search_texture().len() as u64,
        3,
    );
    let [w, h] = settings.post_extent(config);
    set.texture(
        "SMAA edges",
        [w, h, 1],
        wgpu::TextureFormat::Rg8Unorm,
        [1, 1],
        3,
    );
    set.texture(
        "SMAA blending weights",
        [w, h, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        [1, 1],
        3,
    );
}

/// What TAA holds outside its stage sets: the per-slot uniform blocks `HdrPost` makes and the 1x1
/// fallbacks a stage binds when no producer supplies motion or a mask.
pub(crate) fn taa_frame_allocations(
    set: &mut AllocationSet,
    config: FrameConfig,
    settings: &HdrPostSettings,
) {
    if settings.resolve.active_taa().is_none() {
        return;
    }
    set.buffer("slot TAA block", crate::hdr_taa::block_size(), 3);
    if settings.reconstructs_temporally(config) {
        set.buffer("slot temporal camera", crate::hdr_taa::camera_size(), 3);
        set.texture(
            "temporal zero mask",
            [1, 1, 1],
            crate::TEMPORAL_MASK_FORMAT,
            [1, 1],
            3,
        );
    } else {
        set.texture(
            "taa zero velocity",
            [1, 1, 1],
            crate::taa_gpu::VELOCITY_FORMAT,
            [1, config.samples],
            3,
        );
    }
}

/// The TAA history bank and the slot outputs. The history is shared by the three slots and
/// counted once. Temporal reconstruction has no slot output: the stages after it read its history.
/// Native TAA works on the render grid and keeps a linear-depth history for the
/// disocclusion test. Temporal reconstruction keeps its colour history on the output grid and
/// has no depth history; its dilated depth, dilated motion and reconstructed depth are per slot
/// at the render grid.
fn taa_allocations(set: &mut AllocationSet, config: FrameConfig, settings: &HdrPostSettings) {
    if settings.resolve.active_taa().is_none() {
        return;
    }
    let temporal = settings.reconstructs_temporally(config);
    let [w, h] = if temporal {
        config.output_extent()
    } else {
        config.size
    };
    // The history bank is shared by the three slots but belongs to its history key (extents,
    // mode, samples), not to every generation: a resize builds a new bank while the retiring
    // generation still holds the old one. A shared entry must keep one descriptor across
    // generations, so the bank is a plain single entry per generation. When the key is unchanged
    // and the bank is reused, a retiring generation is counted twice until it retires.
    let colour = crate::taa_gpu::FORMAT;
    set.texture("taa history", [w, h, 1], colour, [1, 1], 1);
    if temporal {
        // The upscale pass reads one colour history and writes the other, see `taa_upscale_gpu`.
        set.texture("taa history alternate", [w, h, 1], colour, [1, 1], 1);
        // Held by the frame targets, one field for every slot: it is cleared, written and read
        // inside one encoded frame. At equal extents the chain is the native TAA and has none.
        let [rw, rh] = config.size;
        set.texture(
            "frame temporal mask",
            [rw, rh, 1],
            crate::TEMPORAL_MASK_FORMAT,
            [1, 1],
            1,
        );
        // Dilated from the frame mask into a field per slot, see `taa_mask_gpu`.
        set.texture(
            "temporal prepared mask",
            [rw, rh, 1],
            crate::TEMPORAL_MASK_FORMAT,
            [1, 1],
            3,
        );
        temporal_reconstruction_allocations(set, config.size);
        if crate::taa_upscale_gpu::locks_enabled() {
            temporal_lock_allocations(set, config.size, [w, h]);
        }
    } else {
        set.texture("taa output", [w, h, 1], colour, [1, 1], 3);
        let depth = crate::taa_gpu::DEPTH_FORMAT;
        set.texture("taa depth history", [w, h, 1], depth, [1, 1], 1);
        set.texture("taa depth output", [w, h, 1], depth, [1, 1], 3);
    }
}
/// What the temporal reconstruction passes write, per slot at the render extent `R`: the dilated
/// depth, the dilated motion, the buffer the previous-coordinate depth is scattered into
/// (4 bytes per texel) and the history confidence plane. They are written and read within one frame of a slot, so they are
/// per-generation entries with no shared descriptor.
fn temporal_reconstruction_allocations(set: &mut AllocationSet, [w, h]: [u32; 2]) {
    set.texture(
        "temporal dilated depth",
        [w, h, 1],
        crate::taa_reconstruct_gpu::DEPTH_FORMAT,
        [1, 1],
        3,
    );
    set.texture(
        "temporal dilated motion",
        [w, h, 1],
        crate::taa_reconstruct_gpu::MOTION_FORMAT,
        [1, 1],
        3,
    );
    set.buffer(
        "temporal reconstructed depth",
        4 * u64::from(w) * u64::from(h),
        3,
    );
    set.texture(
        "temporal depth confidence",
        [w, h, 1],
        crate::taa_reconstruct_gpu::CONFIDENCE_FORMAT,
        [1, 1],
        3,
    );
}
/// The thin-feature lock state, allocated only with locks on: the candidate field per slot at `R`, the lock bank per slot at
/// `O` and the lock history, shared like the colour history and counted once per generation.
fn temporal_lock_allocations(set: &mut AllocationSet, [rw, rh]: [u32; 2], [w, h]: [u32; 2]) {
    set.texture(
        "temporal thin candidates",
        [rw, rh, 1],
        crate::taa_thin_gpu::CANDIDATE_FORMAT,
        [1, 1],
        3,
    );
    let lock = crate::taa_upscale_gpu::FORMAT;
    set.texture("temporal lock bank", [w, h, 1], lock, [1, 1], 3);
    set.texture("temporal lock history", [w, h, 1], lock, [1, 1], 1);
}
/// The display-linear intermediates between tone mapping and a spatial resolve or upscale: FXAA
/// reads an `Rgba16Float` copy, the upscale and native RCAS read `Rgba32Float`.
fn display_input_allocations(
    set: &mut AllocationSet,
    config: FrameConfig,
    settings: &HdrPostSettings,
) {
    let fxaa = settings.resolve.active_fxaa().is_some();
    let upscale = settings.upscale.is_some()
        && config.size != config.output_extent()
        && !settings.reconstructs_temporally(config);
    let [w, h] = settings.post_extent(config);
    if fxaa {
        set.texture(
            "display-linear post input",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            3,
        );
    }
    // With FXAA followed by CAS, the two half-float targets are counted
    // above and in "CAS input". There is no separate upscale input.
    if upscale && !settings.reuse_tone_for_cas(config) {
        set.texture(
            "display-linear post input",
            [w, h, 1],
            wgpu::TextureFormat::Rgba32Float,
            [1, 1],
            3,
        );
    }
    let temporal_rcas = settings.temporal_rcas(config).is_some();
    if temporal_rcas || (settings.native_rcas.is_some() && config.size == config.output_extent()) {
        let [w, h] = settings.post_extent(config);
        set.texture(
            "native RCAS input",
            [w, h, 1],
            wgpu::TextureFormat::Rgba32Float,
            [1, 1],
            3,
        );
    }
}
fn tent_allocations(set: &mut AllocationSet, config: FrameConfig, settings: &HdrPostSettings) {
    if let Some(bloom) = settings
        .bloom
        .filter(|_| matches!(settings.bloom_kernel, crate::BloomKernel::Tent))
    {
        let mut current = settings.post_extent(config);
        let mut sizes = vec![current];
        for _ in 1..bloom.levels {
            if current == [1, 1] {
                break;
            }
            current = current.map(|side| side.div_ceil(2));
            sizes.push(current);
        }
        for (index, &[w, h]) in sizes.iter().enumerate() {
            set.texture(
                "bloom downsample",
                [w, h, 1],
                wgpu::TextureFormat::Rgba16Float,
                [1, 1],
                3,
            );
            if index + 1 < sizes.len() {
                set.texture(
                    "bloom upsample",
                    [w, h, 1],
                    wgpu::TextureFormat::Rgba16Float,
                    [1, 1],
                    3,
                );
            }
        }
    }
}
fn gaussian_allocations(set: &mut AllocationSet, config: FrameConfig, settings: &HdrPostSettings) {
    let (Some(bloom), crate::BloomKernel::SeparablePyramid(_)) =
        (settings.bloom, settings.bloom_kernel)
    else {
        return;
    };
    let Ok(extents) = crate::gaussian_extents(
        settings.post_extent(config),
        bloom.levels,
        bloom.policies.terminal,
    ) else {
        return;
    };
    allocate_gaussian_levels(set, extents, bloom);
    allocate_fixed_bloom_exposure(set, settings, bloom);
}

fn allocate_gaussian_levels(set: &mut AllocationSet, extents: Vec<[u32; 2]>, bloom: crate::Bloom) {
    for (index, [w, h]) in (0_u32..).zip(extents) {
        let blurred = index >= bloom.policies.selection.first_blurred;
        set.texture(
            "Gaussian level and scratch",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            if blurred { 6 } else { 3 },
        );
        if blurred {
            allocate_gaussian_weights(set, bloom.policies.kernel);
        }
    }
}

fn allocate_gaussian_weights(set: &mut AllocationSet, kernel: crate::GaussianKernelRule) {
    set.buffer(
        "Gaussian folded weights",
        crate::gaussian::GAUSSIAN_WEIGHT_BYTES as u64,
        if kernel == crate::GaussianKernelRule::RadiusThird {
            3
        } else {
            6
        },
    );
}

fn allocate_fixed_bloom_exposure(
    set: &mut AllocationSet,
    settings: &HdrPostSettings,
    bloom: crate::Bloom,
) {
    if settings.adaptive.is_none()
        && matches!(
            bloom.policies.extraction,
            crate::BrightExtraction::ToneCurve(_)
        )
    {
        set.buffer("stock fixed bloom exposure", 4, 3);
    }
}
pub fn timing_allocations() -> AllocationSet {
    let mut set = AllocationSet::default();
    let slots = crate::timing::TIMING_SLOTS;
    set.external(
        "frame timestamps",
        u64::from(crate::timing::MAX_PASSES) * 2 * 8 * u64::from(slots),
    );
    set.shared_buffer("timestamp resolve", crate::timing::BUFFER_BYTES, slots);
    set.shared_buffer("timestamp readback", crate::timing::BUFFER_BYTES, slots);
    set.buffer("timestamp submission marker", wgpu::MAP_ALIGNMENT, slots);
    set.counted_at_creation()
}

pub fn exposure_allocations() -> AllocationSet {
    let mut set = AllocationSet::default();
    set.shared_buffer("exposure carry", 16, 1);
    set.shared_buffer("slot exposure", 16, 3);
    set.shared_buffer("slot exposure step", 16, 3);
    set.counted_at_creation()
}

#[cfg(test)]
#[path = "allocation_frame_tests.rs"]
mod frame_tests;
