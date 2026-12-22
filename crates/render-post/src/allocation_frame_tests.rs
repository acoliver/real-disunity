//! The generation's set counts what the post stages create outside their stage-set
//! inventories: the frame velocity attachment, the SMAA lookups and intermediates, the TAA
//! uniform blocks and fallbacks and the timing marker, at the sizes their creation uses.
use super::{
    contour_allocations, smaa_allocations, taa_frame_allocations, target_allocations,
    timing_allocations,
};
use crate::{FrameConfig, HdrPostSettings, PostResolve, SmaaPreset, TIMING_RING_SIZE};
use worldrunner_render_gpu::configuration::AllocationSet;

const SLOTS: u64 = 3;

fn bytes(set: &AllocationSet) -> u64 {
    set.validate(&wgpu::Limits::default()).unwrap()
}

fn settings(resolve: PostResolve) -> HdrPostSettings {
    HdrPostSettings {
        resolve,
        ..HdrPostSettings::default()
    }
}

#[test]
fn the_velocity_attachment_counts_its_samples_when_taa_reads_it() {
    let frame = FrameConfig::new([32, 16], wgpu::TextureFormat::Rgba16Float, 4);
    let texel = u64::from(crate::VELOCITY_FORMAT.block_copy_size(None).unwrap());
    assert_eq!(
        bytes(&target_allocations(frame, true)) - bytes(&target_allocations(frame, false)),
        32 * 16 * texel * 4
    );
}

#[test]
fn smaa_counts_its_lookups_and_intermediates_per_slot() {
    let frame = FrameConfig::new([32, 16], wgpu::TextureFormat::Rgba16Float, 1);
    let resolve = PostResolve::smaa(SmaaPreset::High);
    let smaa = resolve.active_smaa().unwrap();
    let luts = crate::smaa_lut::area_texture(smaa.max_search_steps_diag.is_some()).len()
        + crate::smaa_lut::search_texture().len();
    let [w, h] = settings(resolve).post_extent(frame);
    let per_slot = luts as u64 + u64::from(w) * u64::from(h) * (2 + 4);
    let mut set = AllocationSet::default();
    smaa_allocations(&mut set, frame, &settings(resolve));
    assert_eq!(bytes(&set), per_slot * SLOTS);
    let mut none = AllocationSet::default();
    smaa_allocations(&mut none, frame, &settings(PostResolve::None));
    assert_eq!(bytes(&none), 0);
}

#[test]
fn taa_counts_its_uniform_blocks_and_fallbacks_beside_its_stage_sets() {
    let frame = FrameConfig::new([32, 16], wgpu::TextureFormat::Rgba16Float, 4);
    let mut set = AllocationSet::default();
    taa_frame_allocations(&mut set, frame, &settings(PostResolve::taa(0.9)));
    let zero_velocity = u64::from(crate::VELOCITY_FORMAT.block_copy_size(None).unwrap()) * 4;
    assert_eq!(
        bytes(&set),
        (crate::hdr_taa::block_size() + zero_velocity) * SLOTS
    );
    let mut none = AllocationSet::default();
    taa_frame_allocations(&mut none, frame, &settings(PostResolve::None));
    assert_eq!(bytes(&none), 0);
}

#[test]
fn timing_counts_every_ring_slot_at_its_creation_sizes() {
    let slots = u64::try_from(TIMING_RING_SIZE).unwrap();
    let buffers = slots * 2 * crate::timing::BUFFER_BYTES;
    let query_sets = slots * u64::from(crate::timing::MAX_PASSES) * 2 * 8;
    let markers = slots * wgpu::MAP_ALIGNMENT;
    assert_eq!(bytes(&timing_allocations()), buffers + query_sets + markers);
}

#[test]
fn contour_display_input_uses_the_post_extent_for_a_non_temporal_upscale() {
    let output = [64, 32];
    let render = [32, 16];
    let frame =
        FrameConfig::new(output, wgpu::TextureFormat::Rgba16Float, 1).with_render_extent(render);
    let settings = HdrPostSettings {
        upscale: Some(worldrunner_render_plan::post::UpscaleSettings {
            mode: worldrunner_render_plan::post::UpscaleMode::Bilinear,
            sharpness: None,
        }),
        ..HdrPostSettings::default()
    };
    assert_eq!(settings.post_extent(frame), render);
    assert_eq!(frame.output_extent(), output);
    let buffers = (96 * 256 + 32 + 32 + 16) * SLOTS;
    let expected = 16 * u64::from(render[0]) * u64::from(render[1]) * SLOTS;
    assert_eq!(
        bytes(&contour_allocations(frame, settings)) - buffers,
        expected
    );
    let plain = FrameConfig::new(render, wgpu::TextureFormat::Rgba16Float, 1);
    assert_eq!(
        bytes(&contour_allocations(plain, HdrPostSettings::default())),
        expected + buffers
    );
}
