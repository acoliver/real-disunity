//! Offscreen work through the checked operations: resolving player shaders, packing property
//! layers and building the operations of a frame.

use worldrunner_render_post::contracts::encode_stats::EncodeStats;

mod blit;
mod blit_values;
mod block_sources;
mod buffers;
mod camera;
mod camera_admission;
mod camera_descriptor_feedback;
mod camera_probe;
mod camera_report;
mod camera_sets;
mod common_parameters;
pub(super) use retained_planning::{cleared, image, lists_frame};
mod comparison;
mod constants;
mod copy;
mod defaults;
mod depth_only;
mod dots_instances;
mod dots_window;
mod formats;
mod indirect;
mod keep;
mod layers;
mod lifetime;
mod lists;
#[path = "offscreen/mesh_pending.rs"]
mod mesh_pending;
mod mips;
mod multiple_targets;
mod plan_bench;
mod procedural;
mod raster_override;
mod rekeyed_frames;
mod replay_output;
mod resample;
mod resolve;
mod retained_planning;
mod rig;
mod sample_levels;
mod sampler;
mod shapes;
mod shared_view;
mod source_array;
mod stand_ins;
mod stencil;
mod storage;
mod taps;
mod texel_size;
mod undeclared;
mod undeclared_cube;
mod undeclared_volume;
mod unfilterable;
mod views;
mod volume;

fn packet_counts(stats: &EncodeStats) -> (usize, usize) {
    (stats.draws_fresh_checked, stats.draws_packet_reused)
}
