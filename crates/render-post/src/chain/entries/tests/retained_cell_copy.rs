//! One BC1 block at the tail of two arrays. Only the selected cell may change.
use super::{FORMAT, feature};
use crate::operations_copy_rules_tests::compressed_device;
use crate::operations_padding_tests::read;
use crate::operations_tests::buffer;
use crate::{
    AttachmentView, BorrowedFeature, CopyOutput, DrawContext, DrawRecord, FeatureDeclaration,
    FeaturePass, FrameConfig, FrameEntries, FrameError, FramePlan, PassSlot, PlanningViews,
    PostChain, PrepareContext, PreparedAccess, PreparedCommands, PreparedFeature, PreparedRefusal,
    PreparedWrite, ResourceRef, Resources, SceneDepth,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use wgpu::{BufferUsages, Device, Queue, Texture, TextureUsages};

const SOURCE: ResourceRef = ResourceRef {
    mip: 3,
    layer: 1,
    ..ResourceRef::new("submitted blocks")
};
const DESTINATION: ResourceRef = ResourceRef {
    mip: 2,
    layer: 2,
    ..ResourceRef::new("compact blocks")
};
const NEIGHBOUR: ResourceRef = ResourceRef {
    layer: 1,
    ..DESTINATION
};
const BLOCK: wgpu::Extent3d = wgpu::Extent3d {
    width: 4,
    height: 4,
    depth_or_array_layers: 1,
};

fn info(texture: &Texture, cell: ResourceRef) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: cell.mip,
        origin: wgpu::Origin3d {
            x: 0,
            y: 0,
            z: cell.layer,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

fn array(device: &Device, cell: ResourceRef) -> Texture {
    let side = 2 << cell.mip;
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(cell.name),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 3,
        },
        mip_level_count: cell.mip + 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bc1RgbaUnorm,
        usage: TextureUsages::COPY_SRC | TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

struct Cells {
    source: Texture,
    destination: Texture,
}

impl Cells {
    fn submitted(device: &Device, queue: &Queue, mode: Mode) -> Self {
        let source = array(device, SOURCE);
        let destination = array(device, DESTINATION);
        for (texture, cell, byte) in [
            (&source, SOURCE, 37),
            (&source, ResourceRef { layer: 0, ..SOURCE }, 81),
            (&destination, DESTINATION, 13),
            (&destination, NEIGHBOUR, 59),
        ] {
            if cell != SOURCE || !matches!(mode, Mode::SiblingOnly) {
                queue.write_texture(
                    info(texture, cell),
                    &[byte; 8],
                    wgpu::TexelCopyBufferLayout::default(),
                    BLOCK,
                );
            }
        }
        queue.submit([]);
        Self {
            source,
            destination,
        }
    }

    fn plan(&self, views: &mut PlanningViews<'_>, mode: Mode) {
        let source = AttachmentView::new(SOURCE, &self.source).unwrap();
        let source = if matches!(mode, Mode::SiblingOnly) {
            source.with_initialized_allocation()
        } else {
            source.with_retained_contents()
        };
        let destination = AttachmentView::new(DESTINATION, &self.destination)
            .unwrap()
            .with_initialized_allocation();
        assert_eq!(source.size(), [2, 2]);
        assert_eq!(destination.size(), source.size());
        views.extend_checked(vec![source.clone()]).unwrap();
        views.mark_prepared(destination);
        if matches!(mode, Mode::Conflict) {
            // A later planning call writes the cell the first caller already named as a read.
            views.mark_prepared(source);
        }
    }

    fn check(&self, device: &Device, queue: &Queue, expected: u8) {
        let staging = buffer(device, 768, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for (texture, cell, offset) in [
            (&self.destination, DESTINATION, 0),
            (&self.destination, NEIGHBOUR, 256),
            (&self.source, ResourceRef { layer: 0, ..SOURCE }, 512),
        ] {
            encoder.copy_texture_to_buffer(
                info(texture, cell),
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        ..Default::default()
                    },
                },
                BLOCK,
            );
        }
        queue.submit([encoder.finish()]);
        let bytes = read(device, &staging);
        assert_eq!(&bytes[..8], &[expected; 8]);
        assert_eq!(&bytes[256..264], &[59; 8]);
        assert_eq!(&bytes[512..520], &[81; 8]);
    }
}

// A real earlier write in the conflicting plan. Refusal must precede recording.
struct EarlierUpload {
    input: wgpu::Buffer,
    target: Texture,
    recordings: Arc<AtomicUsize>,
}

impl PreparedCommands for EarlierUpload {
    fn writes(&self) -> Vec<PreparedWrite> {
        vec![PreparedWrite::layer(&self.target, SOURCE.mip, SOURCE.layer)]
    }

    fn retain(&self, _: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        Ok(())
    }

    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
    ) -> Result<(), PreparedRefusal> {
        self.recordings.fetch_add(1, Ordering::SeqCst);
        encoder.push_debug_group(label);
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.input,
                layout: wgpu::TexelCopyBufferLayout::default(),
            },
            info(&self.target, SOURCE),
            BLOCK,
        );
        encoder.pop_debug_group();
        Ok(())
    }
}

fn stage_source(
    context: &mut PrepareContext<'_>,
    recordings: Arc<AtomicUsize>,
) -> Result<(), FrameError> {
    let upload = EarlierUpload {
        input: buffer(context.device(), 256, BufferUsages::COPY_SRC),
        target: context.resource(SOURCE)?.texture().clone(),
        recordings,
    };
    context.record_prepared(
        "earlier source upload",
        PreparedAccess {
            reads: &[],
            writes: &[SOURCE],
        },
        Box::new(upload),
    )?;
    assert!(context.prepared_contains(SOURCE));
    Ok(())
}

fn raw(
    context: &mut PrepareContext<'_>,
    src: ResourceRef,
    dst: ResourceRef,
) -> Result<(), FrameError> {
    let source = context.resource(src)?.texture().clone();
    let destination = context.resource(dst)?.texture().clone();
    context.copy_texture(info(&source, src), info(&destination, dst), BLOCK);
    Ok(())
}

// Keep the raw control separate from the checked preparation path.
fn copy_cell(
    context: &mut PrepareContext<'_>,
    source: ResourceRef,
    destination: ResourceRef,
) -> Result<(), FrameError> {
    context.copy_retained_cell(source, destination)
}

#[derive(Clone, Copy)]
enum Mode {
    Raw,
    Conflict,
    SiblingOnly,
    Cancel,
    Submit,
}

struct CopyFeature {
    mode: Mode,
    attempts: usize,
    commits: usize,
    published: Arc<AtomicUsize>,
    recordings: Arc<AtomicUsize>,
}

impl PreparedFeature for CopyFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        if matches!(self.mode, Mode::Conflict) {
            stage_source(context, self.recordings.clone())?;
        }
        self.attempts += 1;
        match self.mode {
            Mode::Raw => raw(context, SOURCE, DESTINATION),
            _ => copy_cell(context, SOURCE, DESTINATION),
        }
    }

    fn commit(&mut self, context: &mut PrepareContext<'_>) {
        assert!(context.prepared_contains(DESTINATION));
        self.commits += 1;
        let published = self.published.clone();
        context.publish(move || {
            published.fetch_add(1, Ordering::SeqCst);
        });
    }

    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        DrawRecord::none()
    }
}

fn encode(
    device: &Device,
    encoder: &mut wgpu::CommandEncoder,
    cells: &Cells,
    copy: &mut CopyFeature,
) -> Result<(), FrameError> {
    let (pass, output) = feature(device, "copy output", 0);
    let mut views = vec![output];
    cells.plan(&mut PlanningViews::new(&mut views), copy.mode);
    let mut chain = PostChain::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([4, 4], FORMAT, 1),
        Resources::default(),
        CopyOutput::new(device, FORMAT),
        SceneDepth::Independent,
    )
    .unwrap();
    chain.encode_geometry(
        device,
        encoder,
        &FramePlan {
            entries: FrameEntries::Declared(&[pass]),
            views: &views,
            requested: &[],
        },
        &mut [BorrowedFeature {
            declaration: FeatureDeclaration {
                passes: vec![FeaturePass::new(PassSlot::Opaque)],
                effects: Vec::new(),
            },
            prepared: copy,
        }],
    )
}

fn exercise(mode: Mode, expected: &Result<(), FrameError>) {
    let (device, queue) = compressed_device();
    assert!(
        device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    );
    let cells = Cells::submitted(&device, &queue, mode);
    cells.check(&device, &queue, 13);
    let authority = crate::test_authority(&queue);
    let mut encoder = authority.begin(&device).unwrap();
    let mut copy = CopyFeature {
        mode,
        attempts: 0,
        commits: 0,
        published: Arc::default(),
        recordings: Arc::default(),
    };
    let result = encode(&device, &mut encoder, &cells, &mut copy);
    let before_submit = copy.published.load(Ordering::SeqCst);
    let frame = encoder.finish();
    let submit = matches!(mode, Mode::Submit) && result.is_ok();
    if submit {
        frame.submit().unwrap().index().unwrap();
    } else {
        frame.cancel();
    }
    assert_eq!(copy.attempts, 1);
    assert_eq!(before_submit, 0);
    assert_eq!(copy.recordings.load(Ordering::SeqCst), 0);
    assert_eq!(copy.commits, usize::from(result.is_ok()));
    assert_eq!(copy.published.load(Ordering::SeqCst), usize::from(submit));
    cells.check(&device, &queue, if submit { 37 } else { 13 });
    assert_eq!(&result, expected);
}

#[test]
fn raw_copy_does_not_credit_a_prepared_destination() {
    exercise(Mode::Raw, &Err(FrameError::UnstagedWrite(DESTINATION)));
}

#[test]
fn retained_bc_tail_copies_only_the_selected_cell_on_submission() {
    exercise(Mode::Submit, &Ok(()));
}

#[test]
fn cancelling_a_prepared_bc_tail_copy_preserves_both_cells() {
    exercise(Mode::Cancel, &Ok(()));
}

#[test]
fn a_later_plan_writing_the_retained_source_refuses_the_copy_even_after_staging() {
    exercise(Mode::Conflict, &Err(FrameError::AttachmentHazard(SOURCE)));
}

#[test]
fn a_submitted_sibling_does_not_supply_the_selected_source_cell() {
    exercise(Mode::SiblingOnly, &Err(FrameError::MissingProducer(SOURCE)));
}
