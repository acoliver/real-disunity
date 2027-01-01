//! Game-provided block encoders for persistent compressed page targets.
use super::{GameLevel, GameResourceError, GameTargets, LevelAccess, PageWrite};
use std::collections::HashSet;
use thiserror::Error;
use worldrunner_render_post::{
    FrameError, PrepareContext, PreparedAccess, PreparedCommands, PreparedRefusal, ResourceRef,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceKind,
};
use worldrunner_render_program::module::StageProgram;
use worldrunner_render_program::runtime::{
    BlockSource, ComputeProgram, Import, ImportedDispatch, PreparedBlockTransfer, PreparedDispatch,
    ProgramRuntime, TextureHandle,
};

/// A mip's source target and constant imports. The source mip is its index in the encoder chain.
#[derive(Clone, Debug)]
pub struct PageEncoderMip {
    pub source_target: &'static str,
    pub constants: Vec<Import>,
}

/// A reflected storage binding and its block-compressed page target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageEncoderOutput {
    pub binding: &'static str,
    pub target: &'static str,
}

/// Game-authored compute stage and its source, per-mip constants and outputs.
#[derive(Clone)]
pub struct PageEncoderSpec {
    pub stage: StageProgram,
    pub source_semantic: &'static str,
    pub workgroup_size: [u32; 2],
    pub mips: Vec<PageEncoderMip>,
    pub outputs: Vec<PageEncoderOutput>,
}

/// A rejected encoder declaration or page preparation.
#[derive(Debug, Error)]
pub enum PageEncoderError {
    #[error("target {target} must be block-compressed, got {format:?}")]
    DestinationFormat {
        target: &'static str,
        format: wgpu::TextureFormat,
    },
    #[error("target {target} has {actual} mips, encoder declares {expected}")]
    MipCount {
        target: &'static str,
        expected: usize,
        actual: u32,
    },
    #[error("page encoder must declare at least one mip and one output")]
    EmptyDeclaration,
    #[error("target {target} does not contain page layer {layer}")]
    PageOutsideTarget { target: &'static str, layer: u32 },
    #[error("source target {target} does not contain layer {layer}")]
    SourceLayerOutsideTarget { target: &'static str, layer: u32 },
    #[error("target {target} does not contain mip {mip}")]
    MipOutsideTarget { target: &'static str, mip: u32 },
    #[error("target {target} has unsupported block size {bytes}")]
    BlockSize { target: &'static str, bytes: u32 },
    #[error("target {target} encoder binding does not use storage format {format:?}")]
    OutputBindingFormat {
        target: &'static str,
        format: wgpu::TextureFormat,
    },
    #[error("target {target} is not declared as a persistent page target")]
    InvalidTarget { target: &'static str },
    #[error("target {target} has no reflected encoder binding {binding}")]
    MissingBinding {
        target: &'static str,
        binding: &'static str,
    },
    #[error("encoder dispatch for target {target} failed: {source}")]
    Dispatch {
        target: &'static str,
        #[source]
        source: worldrunner_render_program::error::ProgramError,
    },
    #[error("block transfer to target {target} failed: {source}")]
    Transfer {
        target: &'static str,
        #[source]
        source: worldrunner_render_program::error::ProgramError,
    },
    #[error("encoder workgroup size must be nonzero")]
    WorkgroupSize,
    #[error("target {target} extent does not match the encoder output extent")]
    ExtentMismatch { target: &'static str },
    #[error("source target {target} is smaller than the encoder output extent")]
    SourceExtent { target: &'static str },
    #[error("target {target} output write was not declared prepared")]
    UnplannedWrite { target: &'static str },
    #[error(
        "source target {target} level {mip} layer {layer} was not written in this or an earlier submitted frame"
    )]
    UnwrittenSource {
        target: &'static str,
        mip: u32,
        layer: u32,
    },
    #[error("source target {target} level {mip} layer {layer} is planned but not staged yet")]
    UnstagedSource {
        target: &'static str,
        mip: u32,
        layer: u32,
    },
    #[error(transparent)]
    Program(#[from] worldrunner_render_program::error::ProgramError),
    #[error(transparent)]
    Resource(#[from] GameResourceError),
    #[error(transparent)]
    Frame(#[from] FrameError),
}

struct OutputImage {
    image: TextureHandle,
}

struct Encoder {
    spec: PageEncoderSpec,
    program: ComputeProgram,
    outputs: Vec<Vec<OutputImage>>,
}

/// Block encoder images and pipelines retained for one renderer generation.
pub struct PageEncoder {
    encoders: Vec<Encoder>,
}

impl PageEncoder {
    /// Validates targets and allocates each output's per-mip block image once.
    pub fn build(
        runtime: &mut ProgramRuntime,
        targets: &GameTargets,
        specs: Vec<PageEncoderSpec>,
    ) -> Result<Self, PageEncoderError> {
        let mut encoders = Vec::with_capacity(specs.len());
        for spec in specs {
            let encoder = build_encoder(runtime, targets, spec)?;
            encoders.push(encoder);
        }
        Ok(Self { encoders })
    }

    /// Prepares all dispatches and transfers before staging either, then returns their exact page writes.
    pub fn prepare(
        &self,
        runtime: &mut ProgramRuntime,
        context: &mut PrepareContext<'_>,
        targets: &GameTargets,
        page_layer: u32,
        source_layer: u32,
    ) -> Result<Vec<PageWrite>, PageEncoderError> {
        let work = prepare_work(
            &self.encoders,
            runtime,
            context,
            targets,
            page_layer,
            source_layer,
        )?;
        validate_prepared(context, &work.writes)?;
        for step in work.steps {
            context.record_prepared(
                "page encoder dispatch",
                PreparedAccess {
                    reads: &step.reads,
                    writes: &[],
                },
                Box::new(OwnedDispatch(step.dispatch)),
            )?;
            for (transfer, write) in step.transfers.into_iter().zip(step.writes) {
                let resource = resource(write);
                context.record_prepared(
                    "page encoder block transfer",
                    PreparedAccess {
                        reads: &[],
                        writes: std::slice::from_ref(&resource),
                    },
                    Box::new(OwnedTransfer(transfer)),
                )?;
            }
        }
        Ok(work.writes)
    }
}

fn build_encoder(
    runtime: &mut ProgramRuntime,
    targets: &GameTargets,
    spec: PageEncoderSpec,
) -> Result<Encoder, PageEncoderError> {
    if spec.workgroup_size.contains(&0) {
        return Err(PageEncoderError::WorkgroupSize);
    }
    if spec.mips.is_empty() || spec.outputs.is_empty() {
        return Err(PageEncoderError::EmptyDeclaration);
    }
    binding(&spec, spec.source_semantic, spec.mips[0].source_target)?;
    let mut output_images: Vec<Vec<OutputImage>> = std::iter::repeat_with(Vec::new)
        .take(spec.outputs.len())
        .collect();
    let block_program = runtime.compute_program(&spec.stage)?;
    for (index, output) in spec.outputs.iter().enumerate() {
        output_images[index] = build_output(runtime, targets, &spec, *output)?;
    }
    for (index, mip) in spec.mips.iter().enumerate() {
        let source =
            targets
                .texture(mip.source_target)
                .map_err(|_| PageEncoderError::InvalidTarget {
                    target: mip.source_target,
                })?;
        let source_mip = u32::try_from(index).map_err(|_| PageEncoderError::EmptyDeclaration)?;
        if index >= source.mip_level_count() as usize {
            return Err(PageEncoderError::MipOutsideTarget {
                target: mip.source_target,
                mip: source_mip,
            });
        }
        for output in &spec.outputs {
            let destination =
                targets
                    .texture(output.target)
                    .map_err(|_| PageEncoderError::InvalidTarget {
                        target: output.target,
                    })?;
            if !extent_at_least(&source, source_mip, &destination, source_mip) {
                return Err(PageEncoderError::SourceExtent {
                    target: output.target,
                });
            }
        }
    }
    Ok(Encoder {
        spec,
        program: block_program,
        outputs: output_images,
    })
}

fn build_output(
    runtime: &mut ProgramRuntime,
    targets: &GameTargets,
    spec: &PageEncoderSpec,
    output: PageEncoderOutput,
) -> Result<Vec<OutputImage>, PageEncoderError> {
    let address = binding(spec, output.binding, output.target)?;
    let texture = targets
        .texture(output.target)
        .map_err(|_| PageEncoderError::InvalidTarget {
            target: output.target,
        })?;
    let valid_page = targets
        .page_target_shape(output.target)
        .is_some_and(|(_, _, persistent)| persistent)
        && !targets.is_route_target(output.target);
    if !valid_page {
        return Err(PageEncoderError::InvalidTarget {
            target: output.target,
        });
    }
    if !texture.format().is_compressed() {
        return Err(PageEncoderError::DestinationFormat {
            target: output.target,
            format: texture.format(),
        });
    }
    if texture.mip_level_count() as usize != spec.mips.len() {
        return Err(PageEncoderError::MipCount {
            target: output.target,
            expected: spec.mips.len(),
            actual: texture.mip_level_count(),
        });
    }
    let bytes = texture.format().block_copy_size(None).unwrap_or(0);
    let format = block_image_format(output.target, bytes)?;
    validate_output_kind(spec, output.target, address, format)?;
    let mut images = Vec::new();
    for mip in 0..texture.mip_level_count() {
        let extent = mip_extent(&texture, mip);
        let image = runtime.create_storage_texture(
            &format!("page encoder {} mip {mip}", output.target),
            [extent[0].div_ceil(4), extent[1].div_ceil(4), 1],
            wgpu::TextureDimension::D2,
            format,
        )?;
        images.push(OutputImage { image });
    }
    Ok(images)
}

fn block_image_format(
    target: &'static str,
    bytes: u32,
) -> Result<wgpu::TextureFormat, PageEncoderError> {
    match bytes {
        8 => Ok(wgpu::TextureFormat::Rg32Uint),
        16 => Ok(wgpu::TextureFormat::Rgba32Uint),
        other => Err(PageEncoderError::BlockSize {
            target,
            bytes: other,
        }),
    }
}

fn validate_output_kind(
    spec: &PageEncoderSpec,
    target: &'static str,
    address: BindingAddress,
    expected: wgpu::TextureFormat,
) -> Result<(), PageEncoderError> {
    let kind = spec
        .stage
        .declarations()
        .resources
        .find(address)
        .map(|entry| entry.kind);
    if matches!(kind, Some(ResourceKind::StorageImage { format, .. }) if format == expected) {
        return Ok(());
    }
    Err(PageEncoderError::OutputBindingFormat {
        target,
        format: expected,
    })
}

type OutputSource = (&'static str, [u32; 2], TextureHandle);
type PreparedMip = (PreparedDispatch, Vec<PreparedBlockTransfer>, Vec<PageWrite>);

struct PreparedEncoderStep {
    reads: Vec<ResourceRef>,
    dispatch: PreparedDispatch,
    transfers: Vec<PreparedBlockTransfer>,
    writes: Vec<PageWrite>,
}

struct PreparedEncoderWork {
    steps: Vec<PreparedEncoderStep>,
    writes: Vec<PageWrite>,
}

fn prepare_work(
    encoders: &[Encoder],
    runtime: &mut ProgramRuntime,
    context: &PrepareContext<'_>,
    targets: &GameTargets,
    page_layer: u32,
    source_layer: u32,
) -> Result<PreparedEncoderWork, PageEncoderError> {
    let mut work = PreparedEncoderWork {
        steps: Vec::new(),
        writes: Vec::new(),
    };
    for encoder in encoders {
        for mip in 0..encoder.spec.mips.len() {
            let reads = source_read(context, targets, &encoder.spec.mips[mip], mip, source_layer)?;
            let (dispatch, transfers, writes) =
                prepare_mip(encoder, runtime, targets, mip, page_layer, source_layer)?;
            work.writes.extend(writes.iter().copied());
            work.steps.push(PreparedEncoderStep {
                reads,
                dispatch,
                transfers,
                writes,
            });
        }
    }
    Ok(work)
}

fn prepare_mip(
    encoder: &Encoder,
    runtime: &mut ProgramRuntime,
    targets: &GameTargets,
    mip_index: usize,
    page_layer: u32,
    source_layer: u32,
) -> Result<PreparedMip, PageEncoderError> {
    let mip = &encoder.spec.mips[mip_index];
    let (mut imports, outputs) = prepare_outputs(encoder, runtime, targets, mip_index, page_layer)?;
    imports.push(source_import(
        encoder,
        targets,
        mip,
        mip_index,
        source_layer,
    )?);
    let extent = outputs[0].1;
    if outputs.iter().any(|(_, next, _)| *next != extent) {
        return Err(PageEncoderError::ExtentMismatch {
            target: outputs[0].0,
        });
    }
    let groups = [
        extent[0]
            .div_ceil(4)
            .div_ceil(encoder.spec.workgroup_size[0]),
        extent[1]
            .div_ceil(4)
            .div_ceil(encoder.spec.workgroup_size[1]),
        1,
    ];
    let dispatch = runtime
        .prepare_imported_dispatch(&ImportedDispatch {
            program: &encoder.program,
            bindings: &[],
            imports: &imports,
            groups,
            owners: &[],
        })
        .map_err(|source| PageEncoderError::Dispatch {
            target: encoder.spec.outputs[0].target,
            source,
        })?;
    let (transfers, writes) = prepare_transfers(runtime, targets, outputs, mip_index, page_layer)?;
    Ok((dispatch, transfers, writes))
}

fn prepare_outputs(
    encoder: &Encoder,
    runtime: &ProgramRuntime,
    targets: &GameTargets,
    mip_index: usize,
    page_layer: u32,
) -> Result<(Vec<Import>, Vec<OutputSource>), PageEncoderError> {
    let mut imports = encoder.spec.mips[mip_index].constants.clone();
    let mut outputs = Vec::new();
    for (index, output) in encoder.spec.outputs.iter().enumerate() {
        let target =
            targets
                .texture(output.target)
                .map_err(|_| PageEncoderError::InvalidTarget {
                    target: output.target,
                })?;
        validate_output_level(output.target, &target, mip_index, page_layer)?;
        let mip = mip_number(mip_index)?;
        let extent = mip_extent(&target, mip);
        let image = encoder.outputs[index][mip_index].image;
        let texture = runtime.gpu_texture(image)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        imports.push(Import::texture(
            EngineSemantic::named(output.binding),
            texture,
            view,
        ));
        outputs.push((output.target, extent, image));
    }
    Ok((imports, outputs))
}

fn validate_output_level(
    name: &'static str,
    texture: &wgpu::Texture,
    mip: usize,
    layer: u32,
) -> Result<(), PageEncoderError> {
    if layer >= texture.depth_or_array_layers() {
        return Err(PageEncoderError::PageOutsideTarget {
            target: name,
            layer,
        });
    }
    if mip >= texture.mip_level_count() as usize {
        return Err(PageEncoderError::MipOutsideTarget {
            target: name,
            mip: mip_number(mip)?,
        });
    }
    Ok(())
}

fn source_import(
    encoder: &Encoder,
    targets: &GameTargets,
    mip: &PageEncoderMip,
    mip_index: usize,
    source_layer: u32,
) -> Result<Import, PageEncoderError> {
    let texture =
        targets
            .texture(mip.source_target)
            .map_err(|_| PageEncoderError::InvalidTarget {
                target: mip.source_target,
            })?;
    if source_layer >= texture.depth_or_array_layers() {
        return Err(PageEncoderError::SourceLayerOutsideTarget {
            target: mip.source_target,
            layer: source_layer,
        });
    }
    if mip_index >= texture.mip_level_count() as usize {
        return Err(PageEncoderError::MipOutsideTarget {
            target: mip.source_target,
            mip: mip_number(mip_index)?,
        });
    }
    targets
        .import_level(
            mip.source_target,
            EngineSemantic::named(encoder.spec.source_semantic),
            GameLevel {
                layer: source_layer,
                mip: mip_number(mip_index)?,
            },
            LevelAccess::Sampled,
        )
        .map_err(Into::into)
}

fn prepare_transfers(
    runtime: &mut ProgramRuntime,
    targets: &GameTargets,
    outputs: Vec<OutputSource>,
    mip_index: usize,
    page_layer: u32,
) -> Result<(Vec<PreparedBlockTransfer>, Vec<PageWrite>), PageEncoderError> {
    let mut transfers = Vec::new();
    let mut writes = Vec::new();
    let mip = mip_number(mip_index)?;
    for (name, extent, image) in outputs {
        let target = targets
            .texture(name)
            .map_err(|_| PageEncoderError::InvalidTarget { target: name })?;
        let transfer = runtime
            .prepare_lent_block_transfer(
                &BlockSource {
                    texture: image,
                    mip: 0,
                    layer: 0,
                    origin: [0, 0],
                    extent: [extent[0].div_ceil(4), extent[1].div_ceil(4)],
                },
                &worldrunner_render_program::runtime::LentBlockDestination {
                    texture: target,
                    mip,
                    layer: page_layer,
                    extent,
                },
                &[],
            )
            .map_err(|source| PageEncoderError::Transfer {
                target: name,
                source,
            })?;
        writes.push(PageWrite {
            target: name,
            layer: page_layer,
            mip,
        });
        transfers.push(transfer);
    }
    Ok((transfers, writes))
}

/// The reads a source level needs: none when this preparation has already staged its write.
fn source_read(
    context: &PrepareContext<'_>,
    targets: &GameTargets,
    mip: &PageEncoderMip,
    mip_index: usize,
    source_layer: u32,
) -> Result<Vec<ResourceRef>, PageEncoderError> {
    let target = mip.source_target;
    let source_mip = mip_number(mip_index)?;
    let read = ResourceRef {
        name: target,
        version: 0,
        mip: source_mip,
        layer: source_layer,
    };
    if context.prepared_contains(read) {
        return Ok(Vec::new());
    }
    if context.prepared_views().any(|view| view.resource() == read) {
        return Err(PageEncoderError::UnstagedSource {
            target,
            mip: source_mip,
            layer: source_layer,
        });
    }
    if !targets.is_mip_written(target, source_layer, source_mip) {
        return Err(PageEncoderError::UnwrittenSource {
            target,
            mip: source_mip,
            layer: source_layer,
        });
    }
    Ok(vec![read])
}

fn extent_at_least(
    source: &wgpu::Texture,
    source_mip: u32,
    destination: &wgpu::Texture,
    destination_mip: u32,
) -> bool {
    let source_extent = mip_extent(source, source_mip);
    let destination_extent = mip_extent(destination, destination_mip);
    source_extent[0] >= destination_extent[0] && source_extent[1] >= destination_extent[1]
}

fn validate_prepared(
    context: &PrepareContext<'_>,
    writes: &[PageWrite],
) -> Result<(), PageEncoderError> {
    let mut unique = HashSet::new();
    for write in writes {
        let resource = resource(*write);
        if !unique.insert(resource)
            || context.prepared_contains(resource)
            || !context
                .prepared_views()
                .any(|view| view.resource() == resource)
        {
            return Err(PageEncoderError::UnplannedWrite {
                target: write.target,
            });
        }
    }
    Ok(())
}

fn resource(write: PageWrite) -> ResourceRef {
    ResourceRef {
        name: write.target,
        version: 0,
        mip: write.mip,
        layer: write.layer,
    }
}

fn binding(
    spec: &PageEncoderSpec,
    semantic: &'static str,
    target: &'static str,
) -> Result<BindingAddress, PageEncoderError> {
    let wanted = BindingSource::Engine(EngineSemantic::named(semantic));
    spec.stage
        .declarations()
        .resources
        .bindings
        .iter()
        .find(|entry| entry.source == wanted)
        .map(|entry| entry.at)
        .ok_or(PageEncoderError::MissingBinding {
            target,
            binding: semantic,
        })
}

fn mip_number(mip: usize) -> Result<u32, PageEncoderError> {
    u32::try_from(mip).map_err(|_| PageEncoderError::EmptyDeclaration)
}

fn mip_extent(texture: &wgpu::Texture, mip: u32) -> [u32; 2] {
    let size = texture.size();
    [(size.width >> mip).max(1), (size.height >> mip).max(1)]
}

struct OwnedDispatch(PreparedDispatch);

impl PreparedCommands for OwnedDispatch {
    fn writes(&self) -> Vec<worldrunner_render_post::PreparedWrite> {
        Vec::new()
    }
    fn retain(&self, encoder: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        self.0.retain(encoder).map_err(PreparedRefusal::new)
    }
    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        _label: &str,
    ) -> Result<(), PreparedRefusal> {
        self.0.record(encoder).map_err(PreparedRefusal::new)
    }
}

struct OwnedTransfer(PreparedBlockTransfer);

impl PreparedCommands for OwnedTransfer {
    fn writes(&self) -> Vec<worldrunner_render_post::PreparedWrite> {
        vec![self.0.writes()]
    }
    fn retain(&self, encoder: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        self.0.retain(encoder).map_err(PreparedRefusal::new)
    }
    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        _label: &str,
    ) -> Result<(), PreparedRefusal> {
        self.0.record(encoder);
        Ok(())
    }
}

#[cfg(test)]
#[path = "page_encoder_tests.rs"]
mod tests;
