#[cfg(test)]
thread_local! {
    static STAGED_POINTER_ENTRIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

mod program_entry;
pub(super) use program_entry::{ProgramAccesses, ProgramEntry};

#[cfg(feature = "test-support")]
pub(crate) mod native_trace;
#[cfg(feature = "test-support")]
pub use native_trace::{
    NativeDrawCommand, NativeOperationKind, NativeOperationRow, NativeTextureBufferCopy,
    NativeTrace, OriginalTraceError, with_original_trace,
};
#[cfg(feature = "test-support")]
#[derive(Clone)]
struct LiveDrawFeatures {
    pub has_depth: bool,
    pub has_timestamps: bool,
    pub has_occlusion_query: bool,
    pub has_multiview: bool,
}

#[cfg(feature = "test-support")]
#[derive(Clone)]
struct LiveAttachmentFeatures {
    pub has_resolve: bool,
    pub has_depth_slice: bool,
}

#[cfg(feature = "test-support")]
#[derive(Clone)]
pub(crate) struct LiveDrawPass {
    raster_id: RasterId,
    actual_color_count: usize,
    actual_slot0_occupied: bool,
    colors: Vec<Option<LiveDrawColor>>,
    features: LiveDrawFeatures,
    attachments: LiveAttachmentFeatures,
    binding_count: usize,
}

#[cfg(feature = "test-support")]
#[derive(Clone)]
pub(crate) struct LiveDrawColor {
    pub typed_view_identity: *const wgpu::TextureView,
    pub descriptor_view_identity: *const wgpu::TextureView,
    pub has_typed_color: bool,
    pub allocation: Option<super::AllocationKey>,
    pub range: Option<super::TextureRange>,
    pub typed_before: Option<u32>,
    pub typed_load: Option<crate::AttachmentLoad>,
    pub typed_store: Option<wgpu::StoreOp>,
    pub descriptor_load: wgpu::LoadOp<wgpu::Color>,
    pub descriptor_store: wgpu::StoreOp,
    pub has_resolve: bool,
    pub has_depth_slice: bool,
}

#[cfg(feature = "test-support")]
impl LiveDrawPass {
    pub(super) fn from_opened(
        pass: &RasterPass,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
        _proof: super::raster::OpenedRasterProof,
    ) -> Self {
        let colors: Vec<Option<LiveDrawColor>> = descriptor
            .color_attachments
            .iter()
            .enumerate()
            .map(|(index, actual)| {
                actual.as_ref().map(|actual| {
                    let typed = pass.colors.get(index).and_then(Option::as_ref);
                    LiveDrawColor {
                        typed_view_identity: typed.map_or(std::ptr::null(), |color| {
                            std::ptr::from_ref(&color.view.view)
                        }),
                        descriptor_view_identity: std::ptr::from_ref(actual.view),
                        has_typed_color: typed.is_some(),
                        allocation: typed.map(|color| color.view.allocation()),
                        range: typed.map(|color| color.view.range().clone()),
                        typed_before: typed.and_then(|color| color.before),
                        typed_load: typed.map(|color| color.load),
                        typed_store: typed.map(|color| color.store),
                        descriptor_load: actual.ops.load,
                        descriptor_store: actual.ops.store,
                        has_resolve: actual.resolve_target.is_some(),
                        has_depth_slice: actual.depth_slice.is_some(),
                    }
                })
            })
            .collect();
        let attachments = LiveAttachmentFeatures {
            has_resolve: colors.iter().flatten().any(|color| color.has_resolve),
            has_depth_slice: colors.iter().flatten().any(|color| color.has_depth_slice),
        };
        Self {
            raster_id: pass.id,
            actual_color_count: descriptor.color_attachments.len(),
            actual_slot0_occupied: descriptor
                .color_attachments
                .first()
                .is_some_and(Option::is_some),
            colors,
            features: LiveDrawFeatures {
                has_depth: descriptor.depth_stencil_attachment.is_some(),
                has_timestamps: descriptor.timestamp_writes.is_some(),
                has_occlusion_query: descriptor.occlusion_query_set.is_some(),
                has_multiview: descriptor.multiview_mask.is_some(),
            },
            attachments,
            binding_count: pass.bindings.len(),
        }
    }
}

#[cfg(feature = "test-support")]
fn descriptor_load_matches(
    typed: crate::AttachmentLoad,
    descriptor: &wgpu::LoadOp<wgpu::Color>,
) -> bool {
    match (typed, descriptor) {
        (crate::AttachmentLoad::Load, wgpu::LoadOp::Load) => true,
        (crate::AttachmentLoad::ClearColor(expected), wgpu::LoadOp::Clear(actual)) => {
            expected.r.to_bits() == actual.r.to_bits()
                && expected.g.to_bits() == actual.g.to_bits()
                && expected.b.to_bits() == actual.b.to_bits()
                && expected.a.to_bits() == actual.a.to_bits()
        }
        _ => false,
    }
}

#[cfg(feature = "test-support")]
pub(super) fn record_draw(draw: &super::CheckedDraw, pass: Option<LiveDrawPass>) {
    native_trace::record_draw(draw.native_command(pass));
}

#[cfg(all(test, feature = "test-support"))]
mod live_draw_tests {
    use super::descriptor_load_matches;
    use crate::AttachmentLoad;

    #[test]
    fn descriptor_load_must_match_typed_clear_exactly() {
        let expected = wgpu::Color {
            r: 1.0,
            g: 0.8,
            b: 0.2,
            a: 1.0,
        };
        assert!(descriptor_load_matches(
            AttachmentLoad::ClearColor(expected),
            &wgpu::LoadOp::Clear(expected),
        ));
        assert!(!descriptor_load_matches(
            AttachmentLoad::ClearColor(expected),
            &wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        ));
        assert!(!descriptor_load_matches(
            AttachmentLoad::ClearColor(expected),
            &wgpu::LoadOp::Load,
        ));
        assert!(descriptor_load_matches(
            AttachmentLoad::Load,
            &wgpu::LoadOp::Load,
        ));
        assert!(!descriptor_load_matches(
            AttachmentLoad::Load,
            &wgpu::LoadOp::Clear(expected),
        ));
    }
}

use wgpu::util::DeviceExt;

use super::operation_validation::Accesses;

use super::{
    BufferUse, BufferView, CheckedBindings, ContractError, FullscreenVertices, RasterId,
    RasterPass, ResourceRegistry, ResourceUse, TextureCopy,
};

/// Work is executed in list order. No operation owns a queue or exposes an encoder.
#[derive(Clone, Debug)]
pub enum TypedWork {
    Raster(RasterPass),
    /// Checked provider packets share exactly one open render pass, in list order.
    Draws {
        pass: RasterPass,
        draws: Vec<super::CheckedDraw>,
    },
    /// A separately authored MSAA resolve boundary. The source remains valid.
    Resolve {
        source: super::CheckedView,
        destination: super::CheckedView,
    },
    Fullscreen {
        pass: RasterPass,
        pipeline: wgpu::RenderPipeline,
        /// Vertex streams the pipeline reads. None draws three vertices with no streams.
        vertices: Option<FullscreenVertices>,
    },
    Compute {
        pipeline: wgpu::ComputePipeline,
        bindings: Vec<(u32, CheckedBindings)>,
        workgroups: [u32; 3],
    },
    CopyBuffer {
        source: BufferView,
        destination: BufferView,
    },
    Upload {
        destination: BufferView,
        bytes: Vec<u8>,
    },
    CopyTexture {
        source: TextureCopy,
        destination: TextureCopy,
    },
    CopyBufferToTexture {
        source: BufferView,
        destination: TextureCopy,
        bytes_per_row: u32,
        rows_per_image: u32,
    },
    CopyTextureToBuffer {
        source: TextureCopy,
        destination: BufferView,
        bytes_per_row: u32,
        rows_per_image: u32,
    },
    ReadbackBuffer {
        source: BufferView,
        destination: BufferView,
    },
    ReadbackTexture {
        source: TextureCopy,
        destination: BufferView,
        bytes_per_row: u32,
        rows_per_image: u32,
    },
}
#[derive(Clone, Debug)]
pub struct TypedOperation {
    pub id: RasterId,
    pub textures: Vec<ResourceUse>,
    pub buffers: Vec<BufferUse>,
    pub work: TypedWork,
    /// Bundles of the draw list, shared by clones. Draw work only.
    pub recording: super::DrawRecording,
}
impl TypedOperation {
    pub fn new(id: RasterId, work: TypedWork) -> Self {
        Self {
            id,
            textures: Vec::new(),
            buffers: Vec::new(),
            work,
            recording: super::DrawRecording::default(),
        }
    }
    pub(crate) fn raster(&self) -> Option<&RasterPass> {
        match &self.work {
            TypedWork::Raster(pass)
            | TypedWork::Draws { pass, .. }
            | TypedWork::Fullscreen { pass, .. } => Some(pass),
            _ => None,
        }
    }
    pub(super) fn raster_bindings(&self) -> &[CheckedBindings] {
        self.raster().map_or(&[], |pass| &pass.bindings)
    }

    pub(super) fn bindings(&self) -> impl Iterator<Item = &CheckedBindings> {
        let compute = match &self.work {
            TypedWork::Compute { bindings, .. } => bindings.as_slice(),
            _ => &[],
        };
        let draws = match &self.work {
            TypedWork::Draws { draws, .. } => draws.as_slice(),
            _ => &[],
        };
        self.raster_bindings()
            .iter()
            .chain(compute.iter().map(|(_, group)| group))
            .chain(draws.iter().flat_map(super::CheckedDraw::bindings))
    }
}
/// Immutable compiled bytes and resource handles. Revalidation precedes every encoding.
pub struct CompiledOperations {
    pub(super) operations: Vec<TypedOperation>,
    pub(super) labels: std::sync::OnceLock<Vec<String>>,
    pub(super) accesses: std::sync::Arc<Vec<Accesses>>,
    pub(super) reads: Vec<ResourceUse>,
    pub(super) device: wgpu::Device,
    pub(super) census: worldrunner_render_gpu::census::MemoryCensus,
    pub(super) staging: std::sync::OnceLock<Vec<Option<StagedUpload>>>,
    /// The packet's net effect on a stock timeline, once a stock schedule has asked for it.
    pub(super) run: std::sync::OnceLock<Option<super::run_summary::RunSummary>>,
}
impl CompiledOperations {
    /// Restricted adapter entry point. Raw raster callbacks must use the legacy entry point.
    pub fn encode_checked(
        &self,
        registry: &ResourceRegistry,
        encoder: &mut wgpu::CommandEncoder,
        timer: Option<&mut crate::PassTimer>,
    ) -> Result<(), ContractError> {
        if self
            .operations
            .iter()
            .any(|operation| matches!(operation.work, TypedWork::Raster(_)))
        {
            #[cfg(feature = "test-support")]
            native_trace::refusal();
            return Err(ContractError::Pipeline);
        }
        #[cfg(feature = "test-support")]
        native_trace::checked_delegation();
        self.encode(registry, encoder, timer, |_, _| {})
    }

    pub fn ids(&self) -> impl Iterator<Item = RasterId> + '_ {
        self.operations.iter().map(|op| op.id)
    }

    /// The immutable typed work, in encode order.
    pub fn operations(&self) -> &[TypedOperation] {
        &self.operations
    }

    /// Removes operation payloads and returns their backing allocation for reuse after retirement.
    pub fn take_reusable_operations(&mut self) -> Vec<TypedOperation> {
        let mut operations = std::mem::take(&mut self.operations);
        operations.clear();
        operations
    }

    /// Sampled reads validated after the last operation.
    pub fn trailing_reads(&self) -> &[ResourceUse] {
        &self.reads
    }

    /// Empty for upload-free packets; otherwise indexed by original operation position.
    pub(super) fn upload_buffers(&self) -> &[Option<StagedUpload>] {
        self.staging
            .get_or_init(|| stage_uploads(&self.device, &self.census, &self.operations))
    }

    /// Stage the packet once for either authored or standalone recording.
    pub(super) fn staged_uploads(
        &self,
    ) -> impl Iterator<Item = (*const TypedOperation, &StagedUpload)> {
        self.operations
            .iter()
            .zip(self.upload_buffers())
            .filter_map(|(op, staging)| {
                let staging = staging.as_ref()?;
                #[cfg(test)]
                STAGED_POINTER_ENTRIES.set(STAGED_POINTER_ENTRIES.get() + 1);
                Some((std::ptr::from_ref(op), staging))
            })
    }

    #[cfg(test)]
    pub(super) fn take_staged_pointer_entries() -> usize {
        STAGED_POINTER_ENTRIES.replace(0)
    }

    /// Validated accesses for one typed operation. Detached later reads have no operation index.
    pub fn operation_accesses(&self, index: usize) -> Option<(&[ResourceUse], &[BufferUse])> {
        Some(
            self.accesses
                .get(index)?
                .observed(self.operations.get(index)?),
        )
    }

    /// Returns the index, ID and checked view of the final write to this texture cell.
    /// A final discard leaves no contents, even if an earlier operation stored a value.
    /// A pass with no draws that loads and stores the cell keeps the earlier writer,
    /// so a depth-only clear does not take over the colour it carries.
    #[must_use]
    pub fn last_texture_writer(
        &self,
        texture: &wgpu::Texture,
        mip: u32,
        layer: u32,
    ) -> Option<(usize, RasterId, &super::CheckedView)> {
        for (index, (operation, accesses)) in self
            .operations
            .iter()
            .zip(self.accesses.iter())
            .enumerate()
            .rev()
        {
            let drawless =
                matches!(&operation.work, TypedWork::Draws { draws, .. } if draws.is_empty());
            let mut last = None;
            let mut preserved = drawless;
            for usage in accesses.textures(operation) {
                let range = usage.view.range();
                if usage.access != super::AccessMode::Read
                    && usage.view.view().texture() == texture
                    && range.mips.contains(&mip)
                    && range.layers.contains(&layer)
                {
                    preserved &= usage.kind == super::UseKind::Attachment
                        && usage.access == super::AccessMode::ReadWrite
                        && usage.store;
                    last = Some(usage);
                }
            }
            if let Some(usage) = last {
                if preserved {
                    continue;
                }
                return usage.store.then_some((index, operation.id, usage.view));
            }
        }
        None
    }

    /// Whether only the named operation writes this buffer, including writes via an alias.
    pub fn has_exclusive_buffer_writer(&self, writer: RasterId, buffer: &BufferView) -> bool {
        let mut found = false;
        for (operation, accesses) in self.operations.iter().zip(self.accesses.iter()) {
            for usage in accesses.buffers(operation) {
                let same_key = usage.view.allocation() == buffer.allocation();
                let same_handle = usage.view.buffer() == buffer.buffer();
                if usage.access == super::AccessMode::Read || !(same_key || same_handle) {
                    continue;
                }
                if !same_key || !same_handle || operation.id != writer {
                    return false;
                }
                found = true;
            }
        }
        found
    }

    pub fn encode(
        &self,
        registry: &ResourceRegistry,
        encoder: &mut wgpu::CommandEncoder,
        mut timer: Option<&mut crate::PassTimer>,
        mut draw: impl FnMut(RasterId, &mut wgpu::RenderPass<'_>),
    ) -> Result<(), ContractError> {
        #[cfg(feature = "test-support")]
        let mut trace = native_trace::begin(self, encoder);
        let preflight = self.preflight(registry, encoder);
        preflight.inspect_err(|_| {
            #[cfg(feature = "test-support")]
            native_trace::refusal();
        })?;
        let staging = self.upload_buffers();
        let labels = self.labels.get_or_init(|| {
            self.operations
                .iter()
                .map(|operation| crate::PassId::Operation(operation.id).to_string())
                .collect()
        });
        for (index, operation) in self.operations.iter().enumerate() {
            #[cfg(feature = "test-support")]
            native_trace::before_operation(index);
            let stamp = timer
                .as_deref_mut()
                .and_then(|timer| timer.stamp(crate::PassId::Operation(operation.id)));
            #[cfg(feature = "test-support")]
            let emission = trace
                .as_ref()
                .and_then(|trace| trace.begin_emission(encoder));
            let upload = staging
                .get(index)
                .and_then(Option::as_ref)
                .map(|staged| &staged.buffer);
            operation.encode(
                encoder,
                OperationEncoding {
                    device: &self.device,
                    staging: upload,
                    stamp: stamp.as_ref(),
                    label: &labels[index],
                    context: None,
                },
                &mut draw,
            );
            #[cfg(feature = "test-support")]
            if let Some(trace) = trace.as_mut() {
                trace.after_compiled(self, index, upload, emission, encoder);
            }
        }
        #[cfg(feature = "test-support")]
        if let Some(trace) = trace {
            trace.finish();
        }
        Ok(())
    }
    fn preflight(
        &self,
        registry: &ResourceRegistry,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), ContractError> {
        super::capture::validate_writes(encoder, self.write_keys())?;
        for (operation, accesses) in self.operations.iter().zip(self.accesses.iter()) {
            for usage in accesses.textures(operation) {
                registry.check_view(usage.view)?;
                usage.view.retain_lease(encoder)?;
            }
            for usage in accesses.buffers(operation) {
                registry.check_buffer(&usage.view)?;
            }
        }
        for usage in &self.reads {
            registry.check_view(&usage.view)?;
            usage.view.retain_lease(encoder)?;
        }
        Ok(())
    }
}
struct OperationEncoding<'a> {
    device: &'a wgpu::Device,
    staging: Option<&'a wgpu::Buffer>,
    stamp: Option<&'a crate::timing::Stamp>,
    label: &'a str,
    context: Option<&'a crate::DrawContext>,
}

impl TypedOperation {
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        OperationEncoding {
            device,
            staging,
            stamp,
            label,
            context,
        }: OperationEncoding<'_>,
        draw: &mut impl FnMut(RasterId, &mut wgpu::RenderPass<'_>),
    ) {
        let _ = context;
        match &self.work {
            TypedWork::Draws { pass, draws } => {
                let replay = self.recording.replay(device, pass, draws);
                pass.encode_named(encoder, stamp, label, |render| match &replay {
                    Some(replay) => replay.execute(render, |_draw, _render| {
                        #[cfg(feature = "test-support")]
                        crate::entry_observation::draw(pass, context);
                    }),
                    None => {
                        for draw in draws {
                            draw.encode_witnessed(render);
                            #[cfg(feature = "test-support")]
                            crate::entry_observation::draw(pass, context);
                        }
                    }
                });
            }
            TypedWork::Resolve {
                source,
                destination,
            } => {
                resolve_pass(self.id, source, destination).encode_named(
                    encoder,
                    stamp,
                    label,
                    |_| {},
                );
            }
            TypedWork::Raster(pass) => {
                pass.encode_named(encoder, stamp, label, |render| {
                    draw(self.id, render.pass_mut());
                });
            }
            TypedWork::Fullscreen {
                pass,
                pipeline,
                vertices,
            } => {
                pass.encode_named(encoder, stamp, label, |render| {
                    let render = render.pass_mut();
                    render.set_pipeline(pipeline);
                    match vertices {
                        Some(vertices) => vertices.encode(render),
                        None => render.draw(0..3, 0..1),
                    }
                });
            }
            TypedWork::Compute {
                pipeline,
                bindings,
                workgroups,
            } => encode_compute(encoder, stamp, label, pipeline, bindings, *workgroups),
            _ => {
                timestamp_boundary(encoder, stamp, label, true);
                self.encode_transfer(encoder, staging);
                timestamp_boundary(encoder, stamp, label, false);
            }
        }
        #[cfg(feature = "test-support")]
        self.observe_work(context);
    }

    #[cfg(feature = "test-support")]
    fn observe_work(&self, context: Option<&crate::DrawContext>) {
        use crate::entry_observation::{self, Recording, WorkKind};
        let kind = match self.work {
            TypedWork::Compute { .. } => WorkKind::Dispatch,
            TypedWork::ReadbackTexture { .. } => WorkKind::TextureReadback,
            TypedWork::ReadbackBuffer { .. } => WorkKind::BufferReadback,
            _ => return,
        };
        entry_observation::record(Recording::Work {
            kind,
            workload: self.id,
            entry: context.map(|context| context.entry),
        });
    }

    fn encode_transfer(&self, encoder: &mut wgpu::CommandEncoder, staging: Option<&wgpu::Buffer>) {
        match &self.work {
            TypedWork::CopyBuffer {
                source,
                destination,
            }
            | TypedWork::ReadbackBuffer {
                source,
                destination,
            } => encoder.copy_buffer_to_buffer(
                &source.buffer,
                source.range.start,
                &destination.buffer,
                destination.range.start,
                source.range.end - source.range.start,
            ),
            TypedWork::Upload { destination, bytes } => encoder.copy_buffer_to_buffer(
                staging.expect("compiled upload staging"),
                0,
                &destination.buffer,
                destination.range.start,
                bytes.len() as u64,
            ),
            TypedWork::CopyTexture {
                source,
                destination,
            } => encoder.copy_texture_to_texture(source.info(), destination.info(), source.size()),
            TypedWork::CopyBufferToTexture {
                source,
                destination,
                bytes_per_row,
                rows_per_image,
            } => encoder.copy_buffer_to_texture(
                super::transfers::buffer_info(source, *bytes_per_row, *rows_per_image),
                destination.info(),
                destination.size(),
            ),
            TypedWork::CopyTextureToBuffer {
                source,
                destination,
                bytes_per_row,
                rows_per_image,
            }
            | TypedWork::ReadbackTexture {
                source,
                destination,
                bytes_per_row,
                rows_per_image,
            } => encoder.copy_texture_to_buffer(
                source.info(),
                super::transfers::buffer_info(destination, *bytes_per_row, *rows_per_image),
                source.size(),
            ),
            _ => unreachable!("render and compute operations handled separately"),
        }
    }
}
fn resolve_pass(
    id: RasterId,
    source: &super::CheckedView,
    destination: &super::CheckedView,
) -> RasterPass {
    RasterPass {
        id,
        colors: vec![Some(super::ColorAttachment {
            view: source.clone(),
            before: Some(source.version()),
            load: crate::AttachmentLoad::Load,
            store: wgpu::StoreOp::Store,
            resolve: Some(destination.clone()),
        })],
        depth: None,
        uses: Vec::new(),
        bindings: Vec::new(),
    }
}

fn timestamp_boundary(
    encoder: &mut wgpu::CommandEncoder,
    stamp: Option<&crate::timing::Stamp>,
    label: &str,
    begin: bool,
) {
    // Empty boundary passes use portable pass timestamps, without requiring
    // the optional encoder-timestamp feature for copy-only operations.
    if let Some(stamp) = stamp {
        let writes = stamp.compute();
        let _pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                query_set: writes.query_set,
                beginning_of_pass_write_index: begin
                    .then_some(writes.beginning_of_pass_write_index.unwrap()),
                end_of_pass_write_index: (!begin)
                    .then_some(writes.end_of_pass_write_index.unwrap()),
            }),
        });
    }
}
fn stage_uploads(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    operations: &[TypedOperation],
) -> Vec<Option<StagedUpload>> {
    let Some(first_upload) = operations
        .iter()
        .position(|operation| matches!(operation.work, TypedWork::Upload { .. }))
    else {
        return Vec::new();
    };
    let mut buffers = Vec::with_capacity(operations.len());
    buffers.resize_with(first_upload, || None);
    buffers.extend(
        operations[first_upload..]
            .iter()
            .map(|op| stage_upload(device, op)),
    );
    let bytes = buffers.iter().flatten().map(wgpu::Buffer::size).sum();
    let counted = std::sync::Arc::new(census.track_owned(
        worldrunner_render_gpu::census::ResourceClass::Staging,
        "ordered upload staging",
        bytes,
    ));
    buffers
        .into_iter()
        .map(|buffer| buffer.map(|buffer| counted_upload(buffer, std::sync::Arc::clone(&counted))))
        .collect()
}

/// One staged upload buffer and the census count that releases when it drops.
#[derive(Clone)]
pub(super) struct StagedUpload {
    pub(super) buffer: wgpu::Buffer,
    pub(super) _counted: std::sync::Arc<worldrunner_render_gpu::census::CensusEntry>,
}

pub(super) fn counted_upload(
    buffer: wgpu::Buffer,
    counted: std::sync::Arc<worldrunner_render_gpu::census::CensusEntry>,
) -> StagedUpload {
    StagedUpload {
        buffer,
        _counted: counted,
    }
}

fn stage_upload(device: &wgpu::Device, operation: &TypedOperation) -> Option<wgpu::Buffer> {
    let TypedWork::Upload { bytes, .. } = &operation.work else {
        return None;
    };
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ordered upload staging"),
        contents: bytes,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    Some(buffer)
}

/// Records one compute dispatch under `label`, binding each checked group in order.
fn encode_compute(
    encoder: &mut wgpu::CommandEncoder,
    stamp: Option<&crate::timing::Stamp>,
    label: &str,
    pipeline: &wgpu::ComputePipeline,
    bindings: &[(u32, CheckedBindings)],
    workgroups: [u32; 3],
) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(label),
        timestamp_writes: stamp.map(crate::timing::Stamp::compute),
    });
    pass.set_pipeline(pipeline);
    for (index, binding) in bindings {
        pass.set_bind_group(*index, binding.group(), binding.dynamic_offsets());
    }
    pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
}
