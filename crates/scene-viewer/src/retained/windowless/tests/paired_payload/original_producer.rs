use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{StageId, contracts::RasterId};
use worldrunner_render_program::ids::{CameraId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::offscreen::{PendingOffscreen, PendingOffscreenIdentity};
use worldrunner_render_program::unity::offscreen::frame::{
    Attachment, Attachments, Camera, Clear, OffscreenFrame, Record, RenderDimension,
    RenderTextureSpec,
};
use worldrunner_render_program::unity::offscreen::{
    OffscreenError, OffscreenState, PairedAtlas, PairedAtlasError,
};
use worldrunner_render_program::unity::runtime::{ProgramArena, ProgramRuntime, TextureHandle};
use worldrunner_render_program::unity::shader::PassSelector;

use super::atlas_writer::{self, AtlasWriterError, AuthoredAtlasDrawExpectation};

const ARENA_BYTES: u64 = 1 << 20;
const ATLAS_TEXTURE: TextureId = TextureId(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProducerMetadata {
    pub record_index: usize,
    pub texture: TextureId,
    pub writer: RasterId,
}

impl ProducerMetadata {
    fn new(record_index: usize, texture: TextureId) -> Result<Self, OriginalAtlasError> {
        let occurrence =
            u32::try_from(record_index).map_err(|_| OriginalAtlasError::WriterIndex)?;
        Ok(Self {
            record_index,
            texture,
            writer: RasterId::new(StageId::new("offscreen clear", 0), occurrence),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum OriginalAtlasError {
    #[error("could not configure the original atlas runtime: {0}")]
    Configuration(String),
    #[error("could not open the original atlas arena: {0}")]
    Arena(String),
    #[error("could not build the original atlas frame: {0}")]
    Build(String),
    #[error("the original atlas target has no runtime texture handle")]
    MissingTextureHandle,
    #[error("could not retain the original atlas texture: {0}")]
    Texture(String),
    #[error("could not author the original atlas clear: {0:?}")]
    Writer(AtlasWriterError),
    #[error("could not append the original typed atlas readback: {0}")]
    Readback(OffscreenError),
    #[error("the original atlas staging descriptor is invalid: {0}")]
    Staging(PairedAtlasError),
    #[error("the original pending offscreen identity could not be attached")]
    Identity,
    #[error("the original clear index exceeds the RasterId range")]
    WriterIndex,
}

/// Owns the untouched original packet and the exact resources used to build it.
pub(super) struct OriginalAtlasProducer {
    pub metadata: ProducerMetadata,
    pub draw_expectation: AuthoredAtlasDrawExpectation,
    pub handle: TextureHandle,
    pub original_handle: wgpu::Texture,
    pub operations: PendingOffscreen,
    pub atlas: PairedAtlas,
    pub identity: PendingOffscreenIdentity,
    runtime: ProgramRuntime,
    arena: ProgramArena,
    state: OffscreenState,
}

/// Builds the original yellow writer and typed readback from borrowed independent fixture inputs.
pub(super) fn produce_original_atlas(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    record_index: usize,
    texture: TextureId,
) -> Result<OriginalAtlasProducer, OriginalAtlasError> {
    let (mut runtime, arena) = runtime_and_arena(device, authority)?;
    let mut state = OffscreenState::new(&runtime);
    let frame = authored_yellow_clear_frame(texture);
    let mut operations = state
        .build(&mut runtime, &arena, &frame)
        .map_err(|error| OriginalAtlasError::Build(format!("{error:?}")))?;
    let handle = state
        .texture_handle(texture)
        .ok_or(OriginalAtlasError::MissingTextureHandle)?;
    let original_handle = runtime
        .gpu_texture(handle)
        .map_err(|error| OriginalAtlasError::Texture(error.to_string()))?;
    let draw_expectation = atlas_writer::replace_authored_yellow_clear(
        device,
        &mut operations,
        record_index,
        texture,
        &original_handle,
    )
    .map_err(OriginalAtlasError::Writer)?;
    let atlas = operations
        .read_back(texture, 0, 0)
        .map_err(OriginalAtlasError::Readback)?
        .into_paired_atlas()
        .map_err(OriginalAtlasError::Staging)?;
    let mut pending = operations.into_pending();
    let identity = pending
        .attach_identity()
        .ok_or(OriginalAtlasError::Identity)?;
    Ok(OriginalAtlasProducer {
        metadata: ProducerMetadata::new(record_index, texture)?,
        draw_expectation,
        handle,
        original_handle,
        operations: pending,
        atlas,
        identity,
        runtime,
        arena,
        state,
    })
}

fn runtime_and_arena(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
) -> Result<(ProgramRuntime, ProgramArena), OriginalAtlasError> {
    let limits = device.limits();
    let runtime = ProgramRuntime::new(
        device.clone(),
        authority.clone(),
        AllocationBudget(ARENA_BYTES),
    );
    let mut configuration = Configuration::new(
        authority,
        (),
        AllocationSet::default(),
        &limits,
        AllocationBudget(ARENA_BYTES * 4),
    )
    .map_err(|error| OriginalAtlasError::Configuration(format!("{error:?}")))?;
    let reservation = configuration
        .reserve::<()>(
            &limits,
            ProgramRuntime::arena_allocations_within(ARENA_BYTES, &limits),
            None,
        )
        .map_err(|error| OriginalAtlasError::Configuration(format!("{error:?}")))?;
    let arena = runtime
        .open_arena(reservation)
        .map_err(|error| OriginalAtlasError::Arena(error.to_string()))?;
    Ok((runtime, arena))
}

fn authored_yellow_clear_frame(texture: TextureId) -> OffscreenFrame {
    OffscreenFrame {
        render_textures: vec![RenderTextureSpec {
            id: texture,
            size: [8, 8],
            dimension: RenderDimension::D2,
            graphics_format: 4,
            depth_bits: 0,
            depth_stencil_format: 0,
            mips: 1,
            srgb: true,
            generation: 0,
        }],
        cameras: BTreeMap::from([(
            CameraId(1),
            Camera {
                culling_mask: 0,
                clear_color: Some([1.0, 1.0, 0.0, 1.0]),
                clear_depth: true,
                pass: PassSelector::Index(0),
                values: PropertyLayer::default(),
                front_face: wgpu::FrontFace::Cw,
                renderers: Arc::default(),
            },
        )]),
        records: vec![Record::Clear {
            target: Attachments::single(Some(Attachment { texture, mip: 0 }), None),
            clear: Clear {
                color: Some([1.0, 1.0, 0.0, 1.0]),
                depth: None,
                stencil: None,
            },
        }],
        ..OffscreenFrame::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authored_frame_is_one_unexported_yellow_eight_pixel_clear() {
        let frame = authored_yellow_clear_frame(ATLAS_TEXTURE);
        assert_eq!(frame.render_textures.len(), 1);
        let target = &frame.render_textures[0];
        assert_eq!(target.id, ATLAS_TEXTURE);
        assert_eq!(target.size, [8, 8]);
        assert_eq!(target.dimension, RenderDimension::D2);
        assert_eq!(target.graphics_format, 4);
        assert!(target.srgb);
        assert_eq!(target.depth_bits, 0);
        assert_eq!(target.mips, 1);
        assert_eq!(frame.cameras.len(), 1);
        let camera = frame.cameras.get(&CameraId(1)).unwrap();
        assert_eq!(camera.culling_mask, 0);
        assert_eq!(camera.clear_color, Some([1.0, 1.0, 0.0, 1.0]));
        assert_eq!(camera.pass, PassSelector::Index(0));
        assert_eq!(camera.renderers.len(), 0);
        assert!(matches!(
            frame.records.as_slice(),
            [Record::Clear {
                target: Attachments { colors, depth: None },
                clear: Clear {
                    color: Some([1.0, 1.0, 0.0, 1.0]),
                    depth: None,
                    stencil: None,
                },
            }] if matches!(colors.as_slice(), [Attachment { texture, mip: 0 }] if *texture == ATLAS_TEXTURE)
        ));
        assert!(frame.materials.is_empty());
        assert!(frame.renderers.is_empty());
        assert!(frame.later_reads.is_empty());
        assert!(frame.taps.is_empty());
    }

    #[test]
    fn producer_metadata_rejects_clear_indices_outside_the_raster_identity() {
        #[cfg(target_pointer_width = "64")]
        assert!(matches!(
            ProducerMetadata::new(
                usize::try_from(u64::from(u32::MAX) + 1).expect("64-bit target fits usize"),
                ATLAS_TEXTURE,
            ),
            Err(OriginalAtlasError::WriterIndex)
        ));
    }

    #[test]
    fn producer_metadata_keeps_the_independent_clear_selection_and_original_handle() {
        let metadata = ProducerMetadata::new(7, ATLAS_TEXTURE).unwrap();
        assert_eq!(metadata.record_index, 7);
        assert_eq!(metadata.texture, ATLAS_TEXTURE);
        assert_eq!(
            metadata.writer,
            RasterId::new(StageId::new("offscreen clear", 0), 7)
        );
        let _: fn(&OriginalAtlasProducer) = |producer| {
            std::hint::black_box((
                producer.metadata.record_index,
                producer.metadata.texture,
                producer.metadata.writer,
                &producer.draw_expectation,
                producer.handle,
                &producer.original_handle,
                &producer.identity,
                &producer.operations,
                &producer.atlas,
                &producer.runtime,
                &producer.arena,
                &producer.state,
            ));
        };
        let _: fn(
            &wgpu::Device,
            &SubmissionAuthority,
            usize,
            TextureId,
        ) -> Result<OriginalAtlasProducer, OriginalAtlasError> = produce_original_atlas;
    }
}
