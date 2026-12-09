//! Stock declarations lower into the shared raster model without changing their operations. A
//! compute pass lowers into the uses it reads and the storage writes it makes, at its position.
use super::operations::ProgramEntry;
use super::raster::{StockCompute, StockPass, StockRaster};
use super::{
    AccessMode, AllocationKey, CheckedView, ColorAttachment, ContractError, DepthAttachment,
    RasterId, RasterPass, ResourceRegistry, ResourceUse, TextureRange, TypedOperation, TypedWork,
    UseKind,
};
use super::{
    buffers::BufferVersions,
    validation::{TextureAccess, Versions, validate_use},
};
use crate::plan_hash::{PlanMap, map_with_capacity};
use crate::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, AuthoredEntry, FeatureDeclaration,
    FeaturePass, FrameEntries, FrameError, PassDeclaration, PassEntry, PassSlot, ResourceRef,
    StageId,
    frame::{EntryFeatures, Product, Textures},
};

/// What the frame holds of one resource: its allocation, the view it attaches, and the version
/// the frame has written it to so far, if it has contents.
struct Held<'a> {
    key: AllocationKey,
    view: &'a wgpu::TextureView,
}
impl Held<'_> {
    fn current(&self, timeline: &Timeline<'_>, resource: ResourceRef) -> Result<u32, FrameError> {
        timeline
            .textures
            .versions_of(timeline.registry, self.key, resource.mip, resource.layer)?
            .0
            .ok_or(FrameError::MissingProducer(resource))
    }

    fn next(&self, timeline: &Timeline<'_>, resource: ResourceRef) -> Result<u32, ContractError> {
        timeline
            .textures
            .versions_of(timeline.registry, self.key, resource.mip, resource.layer)?
            .1
            .map_or(Ok(0), |last| {
                last.checked_add(1).ok_or(ContractError::Producer(self.key))
            })
    }

    fn checked_view(
        &self,
        registry: &ResourceRegistry,
        resource: ResourceRef,
        version: u32,
    ) -> Result<CheckedView, ContractError> {
        registry.view_holding(
            self.key,
            TextureRange::single(resource.mip, resource.layer, wgpu::TextureAspect::All),
            version,
            self.view,
        )
    }
}

/// What the frame holds for each resource.
struct Frame<'a>(PlanMap<ResourceRef, Held<'a>>);
impl<'a> Frame<'a> {
    /// Imports each view's texture once, at version zero when any view of it declares initialized
    /// contents, and holds the view for its resource.
    fn import(
        registry: &mut ResourceRegistry,
        views: &'a [AttachmentView],
        native: Option<&ResourceRegistry>,
    ) -> Result<Self, ContractError> {
        let mut textures = Textures::default();
        let numbers: Vec<usize> = views
            .iter()
            .map(|view| textures.number(view.texture()))
            .collect();
        let mut initialized = vec![false; textures.len()];
        for (view, &number) in views.iter().zip(&numbers) {
            initialized[number] |= view.allocation_initialized();
        }
        let mut keys = vec![None; textures.len()];
        let mut held = map_with_capacity(views.len());
        for (view, &number) in views.iter().zip(&numbers) {
            let initial = initialized[number].then_some(0);
            let key = if let Some(key) = keys[number] {
                key
            } else {
                let key = registry.import_stock(view.texture(), initial, native)?;
                keys[number] = Some(key);
                key
            };
            held.insert(
                view.resource(),
                Held {
                    key,
                    view: view.view(),
                },
            );
        }
        Ok(Self(held))
    }

    fn held(&self, resource: ResourceRef) -> Result<&Held<'a>, FrameError> {
        self.0
            .get(&resource)
            .ok_or(FrameError::AttachmentView(resource))
    }

    fn prepared_writes(
        &self,
        timeline: &mut Timeline<'_>,
        views: &[AttachmentView],
    ) -> Result<Vec<ResourceUse>, FrameError> {
        let mut prepared = Vec::new();
        for view in views.iter().filter(|view| view.prepared_contents()) {
            let resource = view.resource();
            let held = self.held(resource)?;
            let version = held.next(timeline, resource)?;
            let view = held.checked_view(timeline.registry, resource, version)?;
            let usage = ResourceUse::write(view, UseKind::Copy);
            validate_use(timeline.registry, (&usage).into(), &mut timeline.textures)?;
            prepared.push(usage);
        }
        Ok(prepared)
    }

    fn storage_writes(
        &self,
        timeline: &Timeline<'_>,
        pass: &PassDeclaration,
        uses: &mut Vec<ResourceUse>,
    ) -> Result<(), FrameError> {
        for write in pass.storage_writes() {
            let held = self.held(write.resource)?;
            let version = held.next(timeline, write.resource)?;
            let view = held.checked_view(timeline.registry, write.resource, version)?;
            uses.push(ResourceUse::write(view, UseKind::Storage));
        }
        Ok(())
    }

    fn output(
        &self,
        timeline: &Timeline<'_>,
        attachment: &AttachmentDeclaration,
    ) -> Result<(CheckedView, Option<u32>), FrameError> {
        let resource = attachment.resource;
        let held = self.held(resource)?;
        let before = (attachment.load == AttachmentLoad::Load)
            .then(|| held.current(timeline, resource))
            .transpose()?;
        let version = if attachment.read_only && before.is_some() {
            held.current(timeline, resource)?
        } else {
            held.next(timeline, resource)?
        };
        Ok((
            held.checked_view(timeline.registry, resource, version)?,
            before,
        ))
    }

    fn sampled<'f>(
        &self,
        timeline: &Timeline<'_>,
        features: impl Iterator<Item = &'f FeaturePass>,
    ) -> Result<(Vec<ResourceUse>, Vec<crate::SampledRead>), FrameError> {
        let mut uses = Vec::new();
        let mut sampled = Vec::new();
        for resource in features.flat_map(|feature| &feature.reads) {
            let held = self.held(*resource)?;
            let view = held.checked_view(
                timeline.registry,
                *resource,
                held.current(timeline, *resource)?,
            )?;
            sampled.push(crate::SampledRead::new(*resource, view.clone()));
            uses.push(ResourceUse::read(view, UseKind::Sampled));
        }
        Ok((uses, sampled))
    }

    fn compile_feature<'f>(
        &self,
        device: &wgpu::Device,
        timeline: &mut Timeline<'_>,
        index: usize,
        pass: &PassDeclaration,
        features: impl Iterator<Item = &'f FeaturePass>,
    ) -> Result<(StockPass, Vec<crate::SampledRead>), FrameError> {
        let (mut uses, sampled) = self.sampled(timeline, features)?;
        let id = RasterId::new(
            StageId::new("stock geometry", 0),
            u32::try_from(index).expect("bounded pass count"),
        );
        let stock = if pass.compute.is_some() {
            self.storage_writes(timeline, pass, &mut uses)?;
            timeline
                .registry
                .validate_accesses(device, &uses, &mut timeline.textures)
                .map_err(|source| pass_error(id, source))?;
            StockPass::Compute(StockCompute {
                #[cfg(test)]
                id,
                uses,
            })
        } else {
            let raster = self.raster(timeline, pass, id, uses)?;
            timeline
                .registry
                .validate_pass(device, &raster, &mut timeline.textures)
                .map_err(|source| pass_error(id, source))?;
            StockPass::Raster(Box::new(raster))
        };
        Ok((stock, sampled))
    }

    fn raster(
        &self,
        timeline: &Timeline<'_>,
        pass: &PassDeclaration,
        id: RasterId,
        uses: Vec<ResourceUse>,
    ) -> Result<RasterPass, FrameError> {
        let mut colors = Vec::with_capacity(1 + pass.additional_colors.len());
        for attachment in pass.color.iter().chain(&pass.additional_colors) {
            let (view, before) = self.output(timeline, attachment)?;
            colors.push(Some(ColorAttachment {
                view,
                before,
                load: attachment.load,
                store: attachment.store,
                resolve: None,
            }));
        }
        let depth = pass
            .depth
            .as_ref()
            .map(|attachment| {
                let (view, before) = self.output(timeline, attachment)?;
                Ok::<_, FrameError>(DepthAttachment {
                    view,
                    before,
                    load: attachment.load,
                    store: attachment.store,
                    read_only: attachment.read_only,
                })
            })
            .transpose()?;
        Ok(RasterPass {
            id,
            colors,
            depth,
            uses,
            bindings: Vec::new(),
        })
    }
}

struct Timeline<'a> {
    registry: &'a ResourceRegistry,
    textures: Versions,
    buffers: BufferVersions,
}

impl Timeline<'_> {
    fn compile_program(
        &mut self,
        device: &wgpu::Device,
        operation: &TypedOperation,
        staged_upload: Option<&wgpu::Buffer>,
    ) -> Result<ProgramEntry, FrameError> {
        if matches!(operation.work, TypedWork::Raster(_)) {
            return Err(ContractError::Pipeline.into());
        }
        let accesses = self
            .registry
            .validate_operation(device, operation, &mut self.textures, &mut self.buffers)
            .map_err(|source| pass_error(operation.id, source))?;
        Ok(ProgramEntry::new(
            device,
            operation,
            accesses,
            staged_upload,
        ))
    }
}

impl Frame<'_> {
    fn validate_alpha_program(
        &self,
        scene_color: ResourceRef,
        program: &ProgramEntry,
        operation: &TypedOperation,
    ) -> Result<(), FrameError> {
        let overlaps = |usage: TextureAccess<'_>, resource: ResourceRef, key: AllocationKey| {
            usage.view.allocation() == key
                && usage.view.range().overlaps(&TextureRange::single(
                    resource.mip,
                    resource.layer,
                    wgpu::TextureAspect::All,
                ))
        };
        let key = self.held(scene_color)?.key;
        if program
            .texture_writes(operation)
            .any(|usage| overlaps(usage, scene_color, key))
            && program.texture_reads(operation).any(|usage| {
                self.0.iter().any(|(resource, held)| {
                    resource.name == crate::REFLECTION_RADIANCE
                        && overlaps(usage, *resource, held.key)
                })
            })
        {
            return Err(crate::frame::LATE_ALPHA_REFLECTION);
        }
        Ok(())
    }

    fn collect_program_products(
        &self,
        timeline: &mut Timeline<'_>,
        work: (&ProgramEntry, &TypedOperation),
        views: &[AttachmentView],
        pending: &mut PlanMap<ResourceRef, Product>,
    ) -> Result<(), FrameError> {
        for usage in work.0.texture_writes(work.1) {
            for view in views
                .iter()
                .filter(|view| view.texture() == usage.view.view().texture())
            {
                let resource = view.resource();
                let backing = usage.view.allocation();
                if self.held(resource)?.key != backing {
                    continue;
                }
                let range =
                    TextureRange::single(resource.mip, resource.layer, wgpu::TextureAspect::All);
                if usage.view.range().overlaps(&range) {
                    let readable = timeline
                        .textures
                        .versions_of(timeline.registry, backing, resource.mip, resource.layer)?
                        .0
                        .is_some();
                    pending.insert(resource, Product::of_view(view, readable));
                }
            }
        }
        Ok(())
    }
}

fn pass_error(pass: RasterId, source: ContractError) -> ContractError {
    ContractError::Pass {
        pass,
        source: Box::new(source),
    }
}

fn program_imports(entries: FrameEntries<'_>) -> Option<crate::ProgramImports<'_>> {
    match entries {
        FrameEntries::Mixed { imports, .. } => Some(imports),
        FrameEntries::Declared(_) => None,
    }
}

fn staged_uploads(
    imports: Option<crate::ProgramImports<'_>>,
) -> PlanMap<*const TypedOperation, &wgpu::Buffer> {
    imports
        .and_then(|imports| imports.original_packet)
        .into_iter()
        .flat_map(super::CompiledOperations::staged_uploads)
        .collect()
}

pub(crate) fn compile_entries(
    device: &wgpu::Device,
    entries: FrameEntries<'_>,
    views: &[AttachmentView],
    features: &[FeatureDeclaration],
    registry: &mut ResourceRegistry,
) -> Result<StockRaster, FrameError> {
    let imports = program_imports(entries);
    let frame = Frame::import(registry, views, imports.map(|imports| imports.registry))?;
    let staged_uploads = staged_uploads(imports);
    let mut timeline = Timeline {
        registry,
        textures: Versions::default(),
        buffers: BufferVersions::default(),
    };
    let prepared = frame.prepared_writes(&mut timeline, views)?;
    let declarations = entries.declared();
    let declared = EntryFeatures::new(&declarations, features);
    let (mut passes, mut reads) = (
        Vec::with_capacity(declarations.len()),
        Vec::with_capacity(declarations.len()),
    );
    let mut native_outputs = Vec::new();
    let mut pending = map_with_capacity(views.len());
    let mut alpha_color = None;
    let mut resolve = None;
    for work in entries.ordered() {
        match work {
            AuthoredEntry::Feature(pass) => {
                if pass.entry() == PassEntry::new(PassSlot::ReflectionResolve) {
                    resolve = Some((passes.len(), reads.len()));
                }
                if pass.entry() == PassEntry::STOCK_MESH_ALPHA {
                    alpha_color = pass.color.as_ref().map(|color| color.resource);
                }
                let declared_index = reads.len();
                let (compiled, sampled) = frame.compile_feature(
                    device,
                    &mut timeline,
                    declared_index,
                    pass,
                    declared.of_pass(declared_index),
                )?;
                if !pending.is_empty() {
                    native_outputs.extend(
                        pending
                            .drain()
                            .map(|(resource, product)| (declared_index, resource, product)),
                    );
                }
                passes.push(compiled);
                reads.push(sampled);
            }
            AuthoredEntry::Program { operation, .. } => {
                let staged = staged_uploads.get(&std::ptr::from_ref(operation)).copied();
                let program = timeline.compile_program(device, operation, staged)?;
                if let Some(color) = alpha_color {
                    frame.validate_alpha_program(color, &program, operation)?;
                }
                frame.collect_program_products(
                    &mut timeline,
                    (&program, operation),
                    views,
                    &mut pending,
                )?;
                passes.push(StockPass::Program(Box::new(program)));
            }
        }
    }
    if alpha_color.is_some()
        && let Some((ordered, declared)) = resolve
    {
        validate_resolve_inputs(entries, ordered, &reads[declared], &passes)?;
    }
    if let Some(imports) = imports {
        registry.validate_reads(imports.final_reads, &mut timeline.textures)?;
    }
    Ok(StockRaster {
        passes,
        prepared,
        reads,
        native_outputs,
    })
}

/// A retained version can satisfy ordinary sampling. It cannot stand in for a write the
/// frame schedules after its stock resolve.
fn validate_resolve_inputs(
    entries: FrameEntries<'_>,
    resolve: usize,
    reads: &[crate::SampledRead],
    passes: &[StockPass],
) -> Result<(), FrameError> {
    let overlaps_read = |usage: TextureAccess<'_>| {
        usage.access != AccessMode::Read
            && reads.iter().any(|read| {
                usage.view.view().texture() == read.texture()
                    && usage.view.range().overlaps(read.range())
            })
    };
    let first_late = resolve + 1;
    for (entry, pass) in entries
        .ordered()
        .skip(first_late)
        .zip(&passes[first_late..])
    {
        let writes_input = match pass {
            StockPass::Raster(pass) => pass.accesses().iter().any(|usage| {
                // Alpha can update the shared depth for later consumers, after the resolve
                // has read the opaque and water depth already written to it.
                let alpha_depth = entry.entry() == PassEntry::STOCK_MESH_ALPHA
                    && usage.kind == UseKind::Attachment
                    && usage.view.format().is_depth_stencil_format();
                !alpha_depth && overlaps_read(usage.into())
            }),
            StockPass::Compute(pass) => {
                pass.uses.iter().map(TextureAccess::from).any(overlaps_read)
            }
            StockPass::Program(pass) => {
                let AuthoredEntry::Program { operation, .. } = entry else {
                    unreachable!("compiled program has an authored operation");
                };
                pass.texture_writes(operation).any(overlaps_read)
            }
        };
        if writes_input {
            return Err(FrameError::StockOrder {
                pass: PassEntry::new(PassSlot::ReflectionResolve),
                needs: entry.entry(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn compile(
    device: &wgpu::Device,
    passes: &[PassDeclaration],
    views: &[AttachmentView],
    features: &[FeatureDeclaration],
    registry: &mut ResourceRegistry,
) -> Result<StockRaster, ContractError> {
    compile_entries(
        device,
        FrameEntries::Declared(passes),
        views,
        features,
        registry,
    )
    .map_err(|error| match error {
        FrameError::ResourceContract(error) => error,
        other => panic!("invalid test declaration: {other}"),
    })
}

#[cfg(test)]
#[path = "stock_tests.rs"]
mod tests;
