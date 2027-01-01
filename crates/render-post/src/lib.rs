//! Configured linear post/output chains with canonical targets, history ownership and scheduling.
//! Shader policy, adaptation rules and LUT data remain caller-authored.
pub mod contour;
pub use contour::ContourComposite;
pub mod allocation;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod contour_tests;
pub mod contracts;
#[cfg(test)]
mod contracts_tests;
#[cfg(test)]
mod display_policy_tests;
#[cfg(test)]
mod filter_hand_computed_gpu_tests;
#[cfg(test)]
mod filter_reference;
#[cfg(test)]
mod filter_reference_gpu_tests;
#[cfg(test)]
mod fxaa_kernel_tests;
#[cfg(test)]
mod fxaa_quality_gpu_tests;
#[cfg(test)]
mod fxaa_tolerance_tests;
#[cfg(test)]
mod native_rcas_tests;
#[cfg(test)]
mod operations_buffer_scope_tests;
#[cfg(test)]
mod operations_compute_tests;
#[cfg(test)]
mod operations_copy_rules_tests;
#[cfg(test)]
mod operations_draw_test_support;
#[cfg(test)]
mod operations_draw_tests;
#[cfg(test)]
mod operations_fullscreen_streams_tests;
#[cfg(test)]
mod operations_indirect_tests;
#[cfg(test)]
mod operations_padding_tests;
#[cfg(test)]
mod operations_reads_tests;
#[cfg(test)]
mod operations_rebind_tests;
#[cfg(test)]
mod operations_tests;
#[cfg(test)]
mod operations_transfer_tests;
mod pass_labels;
mod plan_hash;
#[cfg(test)]
mod raster_capture_tests;
mod timing;
#[cfg(test)]
mod timing_test_support;
pub use timing::{
    FrameTiming, PassId, PassTimer, PassTiming, StageId, TIMING_RING_SIZE, TimingError, TimingMode,
    TimingSupport,
};
mod bloom_builder;
pub use bloom_builder::BloomPyramid;
mod bloom_policy;
mod chain;
pub use chain::{
    PostChainDestinationAudit, PostChainDestinationClose, PostChainDestinationError,
    encode_program_segment,
};
mod copy;
pub use bloom_policy::{
    BloomLevelSelection, BloomPolicies, BloomReduction, BloomTerminal, BloomTintPass, BrightCurve,
    BrightExtraction, GaussianKernelRule, ToneCurveBright,
};
mod exposure_policy;
mod gaussian;
mod gaussian_gpu;
mod hdr_post;
pub use exposure_policy::{
    ExposureAdaptation, ExposureMetering, PercentileExposure, percentile_luminance,
};
#[cfg(test)]
pub(crate) use exposure_policy::{luminance_key, metering_bin};
pub use gaussian::{
    BloomKernel, GaussianLevel, GaussianTap, GaussianWeights, MAX_BLOOM_LEVELS, gaussian_extents,
    gaussian_weights,
};
mod aces;
mod display_grading;
pub use display_grading::{ColorGrading, Vignette};
mod antialias;
#[cfg(test)]
mod antialias_tests;
mod cas;
#[cfg(test)]
mod cas_reference;
mod cmaa2;
mod cmaa2_gpu;
#[cfg(test)]
mod cmaa2_tests;
mod frame_upload;
mod fullscreen_pipeline;
mod fxaa;
mod hdr_taa;
#[cfg(test)]
mod hdr_temporal_build_tests;
#[cfg(test)]
mod hdr_temporal_reset_tests;
mod history_key;
#[cfg(test)]
mod history_key_tests;
mod history_parity;
mod jitter;
#[cfg(test)]
mod jitter_tests;
#[cfg(test)]
mod mip_bias_tests;
#[cfg(test)]
mod post_extent_allocation_tests;
mod post_filters;
mod scene_color;
mod smaa;
mod smaa_gpu;
mod smaa_lut;
#[cfg(test)]
mod smaa_lut_tests;
#[cfg(test)]
mod smaa_tests;
mod taa;
#[cfg(test)]
mod taa_allocation_tests;
#[cfg(test)]
mod taa_depth_clip_tests;
mod taa_gpu;
#[cfg(test)]
mod taa_gpu_test_support;
#[cfg(test)]
mod taa_gpu_tests;
#[cfg(test)]
mod taa_hdr_test_input;
#[cfg(test)]
mod taa_history_reference;
mod taa_mask_gpu;
#[cfg(test)]
mod taa_overlapping_movers_tests;
mod taa_reconstruct_gpu;
#[cfg(test)]
mod taa_reconstruct_gpu_tests;
#[cfg(test)]
mod taa_reconstruct_test_rig;
#[cfg(test)]
mod taa_reference;
#[cfg(test)]
mod taa_tests;
mod taa_thin_gpu;
#[cfg(test)]
mod taa_thin_tests;
mod taa_upscale_gpu;
#[cfg(test)]
mod taa_upscale_gpu_tests;
#[cfg(test)]
mod taa_velocity;
mod temporal_block;
#[cfg(test)]
mod temporal_block_tests;
mod temporal_camera;
#[cfg(test)]
mod temporal_camera_gpu_tests;
#[cfg(test)]
mod temporal_camera_tests;
#[cfg(test)]
mod temporal_composition_tests;
#[cfg(test)]
mod temporal_depth_motion_scene;
#[cfg(test)]
mod temporal_depth_motion_tests;
#[cfg(test)]
mod temporal_disocclusion_scene;
#[cfg(test)]
mod temporal_disocclusion_tests;
#[cfg(test)]
mod temporal_dolly_scene;
#[cfg(test)]
mod temporal_dolly_tests;
#[cfg(test)]
mod temporal_exposure_tests;
#[cfg(test)]
mod temporal_mask_clear_tests;
#[cfg(test)]
mod temporal_mask_dilate_tests;
#[cfg(test)]
mod temporal_mask_tests;
#[cfg(test)]
mod temporal_quality_scene;
#[cfg(test)]
mod temporal_quality_tests;
#[cfg(test)]
mod temporal_reactive_tests;
#[cfg(test)]
mod temporal_reset_state_tests;
#[cfg(test)]
mod temporal_scene_test_rig;
#[cfg(test)]
mod temporal_thin_feature_scene;
#[cfg(test)]
mod temporal_thin_feature_tests;
#[cfg(test)]
mod temporal_translucent_scene;
#[cfg(test)]
mod temporal_translucent_tests;
#[cfg(test)]
mod temporal_upscale_reference;
#[cfg(test)]
mod temporal_upscale_reference_tests;
pub use antialias::{AntiAliasing, FxaaSettings, MsaaSamples, PostResolve};
pub use cas::CasSettings;
pub use cmaa2::{Cmaa2Preset, Cmaa2Settings};
pub use fxaa::{FxaaKernel, FxaaLuminance, FxaaQuality};
pub use jitter::ProjectionJitter;
pub use smaa::{SmaaEdgeDetection, SmaaPreset, SmaaSettings};
pub use taa::{TAA_UNIFORM_BYTES, TaaSettings, TaaUniform};
pub use temporal_block::{TEMPORAL_BLOCK_BYTES, TemporalBlock};
pub use temporal_camera::{TEMPORAL_CAMERA_BYTES, TemporalCamera};
mod integer_2d;
pub use integer_2d::{
    BlendDivisor, Integer2dError, Layer, LayerCompositePass, MAX_LAYERS, MAX_SPRITE_WORK,
    MAX_SPRITES, Sprite, SpriteMode, SpriteStampPass,
};
mod native_rcas;
mod tone_map;
pub use native_rcas::{NativeRcasSettings, RcasDomain};
mod upscale;
mod xbr;
pub use xbr::{XBR_FACTORS, XBR_UNIFORM_BYTES, XbrFrame, XbrUpscale, xbr_scale};
mod upscale_temporal;
pub use hdr_post::{AdaptiveExposure, Bloom, HdrPostSettings, histogram_bin};
#[cfg(test)]
pub(crate) use hdr_post::{adapt_exposure, target_exposure};
pub use tone_map::{ToneMap, ToneMapOutput};
pub use upscale::SpatialUpscale;
use worldrunner_render_plan::post::{UpscaleMode, UpscaleSettings};
#[cfg(feature = "test-support")]
pub mod entry_observation;
mod frame;
#[cfg(test)]
mod frame_mip_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod game_pass_test_support;
#[cfg(test)]
mod post_upload_staging_tests;
#[cfg(test)]
mod prepare_context_tests;
#[cfg(test)]
mod prepare_texture_copy_tests;
#[cfg(test)]
mod prepared_command_buffers_tests;
#[cfg(test)]
mod prepared_run_tests;
#[cfg(test)]
mod prepared_test_support;
#[cfg(test)]
mod upload_staging_limit_tests;
#[cfg(test)]
mod upload_staging_tests;
pub use frame::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, AuthoredEntry, BorrowedFeature,
    BuildContext, ComputeDeclaration, DrawContext, DrawRecord, DrawRecords, FeatureDeclaration,
    FeatureId, FeaturePass, FrameEntries, FrameError, FrameFeature, FramePlan, FrameState,
    GameFeatureId, GameNode, GameOrder, GamePassId, GraphError, GraphInput, GraphPass,
    PassDeclaration, PassEntry, PassSlot, PlanningViews, PrepareContext, PreparedAccess,
    PreparedCommands, PreparedCompute, PreparedFeature, PreparedRefusal, PreparedWrite,
    ProgramImports, ProgramSegment, ResourceRef, SampledRead, StockNode, StorageWrite,
    assert_send_sync, order, validate_frame,
};
#[cfg(test)]
mod copy_gpu_tests;
#[cfg(test)]
mod gpu_tests;
mod readback;
mod shader;
mod targets;
#[cfg(test)]
mod targets_census_tests;
pub(crate) use chain::StageOutput;
pub use chain::{
    BufferSpec, Operation, PostChain, Resources, Stage, StageFactory, StageSet, StageTarget,
    TimingState,
};
#[cfg(feature = "test-support")]
pub use contracts::{StockCopyDraw, StockDraw, StockEncoderWitness};
pub use copy::{CopyOutput, CopySource};
pub use readback::{BufferReadback, Readback, ReadbackError, unpad_rows, wait_for_map};
#[cfg(feature = "test-support")]
pub use readback::{Layout, TerminalObservationResult, TerminalStagingClaim};
pub use targets::{
    FrameConfig, FrameTargets, SceneDepth, TEMPORAL_MASK_FORMAT, TargetOptions, VELOCITY_FORMAT,
    color_texture, color_texture_with_census,
};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PostError {
    #[error("GPU allocation failed: {0}")]
    Allocation(String),
    #[error(transparent)]
    DriverAllocation(#[from] worldrunner_render_gpu::configuration::DriverAllocationError),
    #[error("unsupported frame profile: {0}")]
    UnsupportedProfile(&'static str),
    #[error("frame delta must be finite and within 0..=10 seconds")]
    FrameDelta,
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("post target extent is empty")]
    EmptyExtent,
    #[error("output extent must contain the render extent")]
    RenderExtent,
    #[error("post extent {size:?} exceeds texture limit {limit}")]
    TextureLimit { size: [u32; 2], limit: u32 },
    #[error("invalid post sample count {0}")]
    SampleCount(u32),
    #[error("unsupported post attachment format {0:?}")]
    UnsupportedFormat(wgpu::TextureFormat),
    #[error("post color attachment cannot use depth/stencil format {0:?}")]
    NonColorFormat(wgpu::TextureFormat),
    #[error("post attachment format {0:?} does not support multisample resolve")]
    UnsupportedResolve(wgpu::TextureFormat),
    #[error("post copy source requires a float texture, got {0:?}")]
    CopySourceFormat(wgpu::TextureFormat),
    #[error("post copy output requires a renderable float color format, got {0:?}")]
    CopyOutputFormat(wgpu::TextureFormat),
    #[error("invalid post resource buffer size {0}")]
    BufferSize(u64),
    #[error("post chain needs exactly one enabled final output stage")]
    OutputStage,
    #[error("post compute dispatch {0:?} exceeds device limits or is empty")]
    Dispatch([u32; 3]),
    #[error("temporal mask extent {actual:?} must equal the internal extent {expected:?}")]
    MaskExtent {
        expected: [u32; 2],
        actual: [u32; 2],
    },
    #[error("post readback source does not match its target contract")]
    ReadbackSource,
    /// The device's free memory cannot hold a post allocation.
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}
impl PostError {
    /// The memory refusal behind this error, including one met while preparing a frame.
    #[must_use]
    pub fn memory_refusal(&self) -> Option<&worldrunner_render_gpu::census::MemoryRefusal> {
        match self {
            Self::Memory(refusal) => Some(refusal),
            Self::Frame(error) => error.memory_refusal(),
            _ => None,
        }
    }
}
impl From<worldrunner_render_plan::post::PostContractError> for PostError {
    fn from(error: worldrunner_render_plan::post::PostContractError) -> Self {
        match error {
            worldrunner_render_plan::post::PostContractError::UnsupportedProfile(message) => {
                Self::UnsupportedProfile(message)
            }
            worldrunner_render_plan::post::PostContractError::EmptyExtent => Self::EmptyExtent,
        }
    }
}
#[cfg(test)]
mod chain_tests;
pub const WGSL: &str = crate::post_wgsl!();

/// Explicit stages and output contract for a single-sample fullscreen triangle.
#[derive(Clone, Copy, Debug)]
pub struct FullscreenDescriptor<'a> {
    pub label: Option<&'a str>,
    pub layout: &'a wgpu::PipelineLayout,
    pub module: &'a wgpu::ShaderModule,
    pub vertex_entry: &'a str,
    pub fragment_entry: &'a str,
    pub format: wgpu::TextureFormat,
    pub constants: &'a [(&'a str, f64)],
}

pub fn fullscreen_pipeline(
    device: &wgpu::Device,
    desc: FullscreenDescriptor<'_>,
) -> wgpu::RenderPipeline {
    let options = wgpu::PipelineCompilationOptions {
        constants: desc.constants,
        ..Default::default()
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: desc.label,
        layout: Some(desc.layout),
        vertex: wgpu::VertexState {
            module: desc.module,
            entry_point: Some(desc.vertex_entry),
            compilation_options: options.clone(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: desc.module,
            entry_point: Some(desc.fragment_entry),
            compilation_options: options,
            targets: &[Some(wgpu::ColorTargetState {
                format: desc.format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct ComputeDescriptor<'a> {
    pub label: Option<&'a str>,
    pub layout: &'a wgpu::PipelineLayout,
    pub module: &'a wgpu::ShaderModule,
    pub entry: &'a str,
    pub constants: &'a [(&'a str, f64)],
}

pub fn compute_pipeline(
    device: &wgpu::Device,
    desc: ComputeDescriptor<'_>,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: desc.label,
        layout: Some(desc.layout),
        module: desc.module,
        entry_point: Some(desc.entry),
        compilation_options: wgpu::PipelineCompilationOptions {
            constants: desc.constants,
            ..Default::default()
        },
        cache: None,
    })
}

/// Load/store and resolve are authored by the caller; no implicit clear or submission.
pub fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: Option<&str>,
    attachment: wgpu::RenderPassColorAttachment<'_>,
    pipeline: &wgpu::RenderPipeline,
    groups: &[&wgpu::BindGroup],
) {
    fullscreen_pass_timed(TimedFullscreenPass {
        encoder,
        label,
        attachments: &[Some(attachment)],
        pipeline,
        groups,
        stamp: None,
        observer: None,
    });
}

struct TimedFullscreenPass<'a, 'audit> {
    encoder: &'a mut wgpu::CommandEncoder,
    label: Option<&'a str>,
    attachments: &'a [Option<wgpu::RenderPassColorAttachment<'a>>],
    pipeline: &'a wgpu::RenderPipeline,
    groups: &'a [&'a wgpu::BindGroup],
    stamp: Option<&'a timing::Stamp>,
    observer: Option<(
        &'a mut chain::PostChainDestinationAudit<'audit>,
        &'a wgpu::TextureView,
    )>,
}

fn fullscreen_pass_timed(pass: TimedFullscreenPass<'_, '_>) {
    let TimedFullscreenPass {
        encoder,
        label,
        attachments,
        pipeline,
        groups,
        stamp,
        observer,
    } = pass;
    let descriptor = wgpu::RenderPassDescriptor {
        label,
        timestamp_writes: stamp.map(timing::Stamp::render),
        color_attachments: attachments,
        ..Default::default()
    };
    if let Some((audit, supplied)) = observer {
        audit.descriptor(&descriptor, supplied);
    }
    let mut pass = encoder.begin_render_pass(&descriptor);
    pass.set_pipeline(pipeline);
    for (index, group) in (0_u32..).zip(groups) {
        pass.set_bind_group(index, *group, &[]);
    }
    pass.draw(0..3, 0..1);
}

/// Rational tone curve with authored coefficients; no engine-owned display look.
#[derive(Clone, Copy, Debug)]
pub struct RationalCurve {
    pub numerator: [f32; 3],
    pub denominator: [f32; 3],
}
impl RationalCurve {
    pub fn evaluate(self, value: f32) -> f32 {
        let [quadratic_num, linear_num, constant_num] = self.numerator;
        let [quadratic_den, linear_den, constant_den] = self.denominator;
        (value * (quadratic_num * value + linear_num) + constant_num)
            / (value * (quadratic_den * value + linear_den) + constant_den)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod readback_gpu_tests;

#[cfg(test)]
mod tone_map_gpu_tests;

#[cfg(test)]
fn test_authority(queue: &wgpu::Queue) -> worldrunner_render_gpu::submission::SubmissionAuthority {
    worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone())
}

/// Records one frame with `record` inside a transaction of a fresh authority on `queue`, which
/// the post uploads require, and leaves it unsubmitted.
#[cfg(test)]
fn record_frame<E: std::fmt::Debug>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    record: impl FnOnce(&mut wgpu::CommandEncoder) -> Result<(), E>,
) -> worldrunner_render_gpu::submission::PreparedFrame {
    test_authority(queue)
        .prepare(device, |encoder, _| record(encoder))
        .unwrap()
}

/// [`record_frame`], then submits the frame.
#[cfg(test)]
fn submit_frame<E: std::fmt::Debug>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    record: impl FnOnce(&mut wgpu::CommandEncoder) -> Result<(), E>,
) -> wgpu::SubmissionIndex {
    record_frame(device, queue, record)
        .submit()
        .unwrap()
        .index()
        .unwrap()
}

#[cfg(test)]
mod upscale_tests;

#[cfg(test)]
mod upscale_hdr_tests;

#[cfg(test)]
mod upscale_temporal_tests;

#[cfg(test)]
mod bloom_policy_tests;

#[cfg(test)]
mod aces_fitted_tests;

#[cfg(test)]
mod fxaa_pc_tests;

#[cfg(test)]
mod fxaa_pc_reference;

/// Resource name of the stock reflection trace and its filtered radiance levels.
pub const REFLECTION_RADIANCE: &str = "reflection radiance";
