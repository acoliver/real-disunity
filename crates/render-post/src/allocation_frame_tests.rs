//! The generation's set counts what the post stages create outside their stage-set
//! inventories: the frame velocity attachment, the SMAA lookups and intermediates, the TAA
//! uniform blocks and fallbacks and the timing marker, at the sizes their creation uses.
use super::{smaa_allocations, taa_frame_allocations, target_allocations, timing_allocations};
use crate::{FrameConfig, HdrPostSettings, PostResolve, SmaaPreset};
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
fn timing_counts_its_submission_markers() {
    let markers = wgpu::MAP_ALIGNMENT * SLOTS;
    assert_eq!(bytes(&timing_allocations()), 16_384 * 3 * 3 + markers);
}
