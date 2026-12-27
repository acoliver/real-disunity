//! Stock declarations lower into the shared raster model without changing their operations. A
//! compute pass lowers into the uses it reads and the storage writes it makes, at its position.
mod before_post;
mod native_depth;
use super::operations::{ProgramAccesses, ProgramEntry};
use super::raster::{StockCompute, StockPass, StockRaster};
use super::{
    AllocationKey, CheckedView, ColorAttachment, ContractError, DepthAttachment, RasterId,
    RasterPass, ResourceRegistry, ResourceUse, TextureRange, TypedOperation, TypedWork, UseKind,
};
use super::{
    buffers::BufferVersions,
    validation::{TextureAccess, Versions, validate_use},
};
use crate::chain::Checks;
use crate::plan_hash::{PlanMap, map_with_capacity};
use crate::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, AuthoredEntry, FeatureDeclaration,
    FeaturePass, FrameError, PassDeclaration, PassEntry, ResourceRef, StageId,
    frame::{EntryFeatures, Product, ProjectedEntries, Textures},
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
            // The plan does not say how the commands write, so the texture has to allow one of
            // the two ways they can.
            let kind = if view.usage().contains(wgpu::TextureUsages::STORAGE_BINDING) {
                UseKind::Storage
            } else {
                UseKind::Copy
            };
            let usage = ResourceUse::write(view, kind);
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
        let occurrence = u32::try_from(index).map_err(|_| ContractError::Pipeline)?;
        let id = RasterId::new(StageId::new("stock geometry", 0), occurrence);
        let stock = if pass.compute.is_some() {
            self.storage_writes(timeline, pass, &mut uses)?;
            timeline
                .registry
                .validate_accesses(device, &uses, &mut timeline.textures)
                .map_err(|source| pass_error(id, source))?;
            StockPass::Compute(StockCompute {
                #[cfg(test)]
                id,
                uses: uses.into(),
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
            uses: uses.into(),
            bindings: Vec::new(),
        })
    }
}

struct Timeline<'a> {
    registry: &'a ResourceRegistry,
    textures: Versions,
    buffers: BufferVersions,
    /// The versions have been moved past the whole packet, so its programs are not walked.
    packet_advanced: bool,
}

impl Timeline<'_> {
    fn compile_program(
        &mut self,
        device: &wgpu::Device,
        operation: &TypedOperation,
        staging: &Staging<'_>,
        index: usize,
    ) -> Result<ProgramEntry, FrameError> {
        if matches!(operation.work, TypedWork::Raster(_)) {
            return Err(ContractError::Pipeline.into());
        }
        let accesses = match staging {
            Staging::Packet { packet, .. } => {
                // The packet was admitted by `compile_operations`; only the versions advance,
                // as one run when the whole packet checks out and otherwise operation by
                // operation, which reports the refusal.
                if !self.packet_advanced {
                    self.registry
                        .advance_versions(
                            operation,
                            &packet.accesses[index],
                            &mut self.textures,
                            &mut self.buffers,
                        )
                        .map_err(|source| pass_error(operation.id, source))?;
                }
                ProgramAccesses::Packet(index)
            }
            Staging::Mixed(..) | Staging::None { .. } => ProgramAccesses::Local(
                self.registry
                    .validate_operation(device, operation, &mut self.textures, &mut self.buffers)
                    .map_err(|source| pass_error(operation.id, source))?,
            ),
        };
        ProgramEntry::new(
            device,
            staging.census(),
            operation,
            accesses,
            staging.get(operation, index),
        )
        .map_err(FrameError::from)
    }
}

impl Frame<'_> {
    fn validate_alpha_program(
        &self,
        scene_color: ResourceRef,
        program: &ProgramEntry,
        operation: &TypedOperation,
        rows: Option<&[super::operation_validation::Accesses]>,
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
            .texture_writes(operation, rows)?
            .any(|usage| overlaps(usage, scene_color, key))
            && program.texture_reads(operation, rows)?.any(|usage| {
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
        rows: Option<&[super::operation_validation::Accesses]>,
    ) -> Result<(), FrameError> {
        for usage in work.0.texture_writes(work.1, rows)? {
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

enum Staging<'a> {
    None {
        census: worldrunner_render_gpu::census::MemoryCensus,
    },
    Packet {
        packet: &'a super::CompiledOperations,
        slots: &'a [Option<super::operations::StagedUpload>],
    },
    Mixed(
        PlanMap<*const TypedOperation, &'a super::operations::StagedUpload>,
        worldrunner_render_gpu::census::MemoryCensus,
    ),
}

impl<'a> Staging<'a> {
    fn access_rows(&self) -> Option<&[super::operation_validation::Accesses]> {
        match self {
            Self::Packet { packet, .. } => Some(packet.accesses.as_slice()),
            Self::Mixed(..) | Self::None { .. } => None,
        }
    }

    fn for_schedule(
        schedule: crate::FrameEntries<'a>,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<Self, FrameError> {
        match schedule {
            crate::FrameEntries::Declared(_) => Ok(Self::None {
                census: census.clone(),
            }),
            crate::FrameEntries::ProgramThenFeatures { packet, .. } => Ok(Self::Packet {
                packet,
                slots: packet.upload_buffers().map_err(FrameError::from)?,
            }),
            crate::FrameEntries::Mixed { imports, .. } => {
                let mut entries = PlanMap::default();
                if let Some(packet) = imports.original_packet {
                    for (operation, staged) in packet.staged_uploads()? {
                        entries.insert(operation, staged);
                    }
                }
                Ok(Self::Mixed(entries, census.clone()))
            }
        }
    }

    fn get(
        &self,
        operation: &TypedOperation,
        packet_position: usize,
    ) -> Option<&super::operations::StagedUpload> {
        match self {
            Self::None { .. } => None,
            Self::Packet { slots, .. } => slots.get(packet_position).and_then(Option::as_ref),
            Self::Mixed(operations, ..) => operations.get(&std::ptr::from_ref(operation)).copied(),
        }
    }

    /// The census a fresh staging buffer for this schedule counts against.
    fn census(&self) -> &worldrunner_render_gpu::census::MemoryCensus {
        match self {
            Self::Packet { packet, .. } => &packet.census,
            Self::Mixed(_, census) | Self::None { census } => census,
        }
    }
}

struct NativeOrder {
    depth: native_depth::NativeDepth,
    color: before_post::NativeBeforePost,
}

impl NativeOrder {
    fn resolve(frame: &Frame<'_>, passes: &[PassDeclaration]) -> Result<Self, FrameError> {
        let allocation = |resource| Ok(frame.held(resource)?.key);
        Ok(Self {
            depth: native_depth::NativeDepth::resolve(passes, allocation)?,
            color: before_post::NativeBeforePost::resolve(passes, allocation)?,
        })
    }

    fn validate(
        &self,
        preceding: usize,
        entry: PassEntry,
        program: &ProgramEntry,
        operation: &TypedOperation,
        rows: Option<&[super::operation_validation::Accesses]>,
    ) -> Result<(), FrameError> {
        for usage in program.texture_reads(operation, rows)? {
            self.depth.check_access(
                preceding,
                entry,
                (usage.view.allocation(), usage.view.range()),
                usage.kind,
                usage.access,
            )?;
        }
        for usage in program.texture_writes(operation, rows)? {
            self.color.check(
                preceding,
                entry,
                usage.view.allocation(),
                usage.view.range(),
            )?;
        }
        Ok(())
    }
}

struct EntryBuildState {
    passes: Vec<StockPass>,
    programs: Vec<ProgramEntry>,
    reads: Vec<Vec<crate::SampledRead>>,
    native_outputs: Vec<(usize, ResourceRef, Product)>,
    pending: PlanMap<ResourceRef, Product>,
    alpha_color: Option<ResourceRef>,
}

struct EntryInputs<'a, 'f, 's> {
    device: &'a wgpu::Device,
    frame: &'a Frame<'f>,
    staging: &'a Staging<'s>,
    order: Option<&'a NativeOrder>,
    views: &'a [AttachmentView],
    declared: &'a EntryFeatures<'a>,
}

impl EntryInputs<'_, '_, '_> {
    fn compile_feature_entry(
        &self,
        timeline: &mut Timeline<'_>,
        pass: &PassDeclaration,
        state: &mut EntryBuildState,
    ) -> Result<(), FrameError> {
        if pass.entry() == PassEntry::STOCK_MESH_ALPHA {
            state.alpha_color = pass.color.as_ref().map(|color| color.resource);
        }
        let index = state.reads.len();
        let (compiled, sampled) = self.frame.compile_feature(
            self.device,
            timeline,
            index,
            pass,
            self.declared.of_pass(index),
        )?;
        if !state.pending.is_empty() {
            state.native_outputs.extend(
                state
                    .pending
                    .drain()
                    .map(|(resource, product)| (index, resource, product)),
            );
        }
        state.passes.push(compiled);
        state.reads.push(sampled);
        Ok(())
    }

    fn compile_program_entry(
        &self,
        timeline: &mut Timeline<'_>,
        entry: PassEntry,
        operation: &TypedOperation,
        state: &mut EntryBuildState,
    ) -> Result<(), FrameError> {
        let program =
            timeline.compile_program(self.device, operation, self.staging, state.programs.len())?;
        let access_rows = self.staging.access_rows();
        if let Some(color) = state.alpha_color {
            self.frame
                .validate_alpha_program(color, &program, operation, access_rows)?;
        }
        if let Some(order) = self.order {
            order.validate(state.reads.len(), entry, &program, operation, access_rows)?;
        }
        self.frame.collect_program_products(
            timeline,
            (&program, operation),
            self.views,
            &mut state.pending,
            access_rows,
        )?;
        let index = state.programs.len();
        state.programs.push(program);
        state.passes.push(StockPass::Program(index));
        Ok(())
    }
}

pub(crate) fn compile_entries(
    device: &wgpu::Device,
    checks: Checks,
    entries: &ProjectedEntries<'_>,
    views: &[AttachmentView],
    features: &[FeatureDeclaration],
    registry: &mut ResourceRegistry,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<StockRaster, FrameError> {
    let schedule = entries.schedule();
    let imports = schedule.program_imports();
    let packet_accesses = match &schedule {
        crate::FrameEntries::ProgramThenFeatures { packet, .. } => {
            Some(std::sync::Arc::clone(&packet.accesses))
        }
        crate::FrameEntries::Declared(_) | crate::FrameEntries::Mixed { .. } => None,
    };
    let frame = Frame::import(registry, views, imports.map(|imports| imports.registry))?;
    let staging = Staging::for_schedule(schedule, census)?;
    let mut timeline = Timeline {
        registry,
        textures: Versions::default(),
        buffers: BufferVersions::default(),
        packet_advanced: false,
    };
    let prepared = frame.prepared_writes(&mut timeline, views)?;
    let declarations = entries.passes();
    let order = if imports.is_some() && checks == Checks::StockOrder {
        Some(NativeOrder::resolve(&frame, declarations)?)
    } else {
        None
    };
    if let Staging::Packet { packet, .. } = &staging {
        // Nothing reads the timeline between the packet's programs but the readable state a
        // program leaves, which the last writer of each resource leaves the same at the end.
        timeline.packet_advanced =
            timeline
                .registry
                .advance_run(packet, &mut timeline.textures, &mut timeline.buffers);
    }
    let declared = EntryFeatures::new(declarations, features);
    let total_entries = schedule.ordered().size_hint().0;
    let program_count = total_entries.saturating_sub(declarations.len());
    let (passes, programs, reads) = (
        Vec::with_capacity(total_entries),
        Vec::with_capacity(program_count),
        Vec::with_capacity(declarations.len()),
    );
    let mut state = EntryBuildState {
        passes,
        programs,
        reads,
        native_outputs: Vec::new(),
        pending: map_with_capacity(views.len()),
        alpha_color: None,
    };
    let inputs = EntryInputs {
        device,
        frame: &frame,
        staging: &staging,
        order: order.as_ref(),
        views,
        declared: &declared,
    };
    compile_ordered_entries(&inputs, schedule, &mut timeline, &mut state)?;
    finish_entries(&mut timeline, state, imports, packet_accesses, prepared)
}

fn finish_entries(
    timeline: &mut Timeline<'_>,
    state: EntryBuildState,
    imports: Option<crate::frame::ProgramImports<'_>>,
    packet_accesses: Option<std::sync::Arc<Vec<super::operation_validation::Accesses>>>,
    prepared: Vec<ResourceUse>,
) -> Result<StockRaster, FrameError> {
    if let Some(imports) = imports {
        timeline
            .registry
            .validate_reads(imports.final_reads, &mut timeline.textures)?;
    }
    Ok(StockRaster {
        programs: state.programs,
        program_accesses: packet_accesses,
        passes: state.passes,
        prepared,
        reads: state.reads,
        native_outputs: state.native_outputs,
    })
}

fn compile_ordered_entries(
    inputs: &EntryInputs<'_, '_, '_>,
    schedule: crate::FrameEntries<'_>,
    timeline: &mut Timeline<'_>,
    state: &mut EntryBuildState,
) -> Result<(), FrameError> {
    for work in schedule.ordered() {
        match work {
            AuthoredEntry::Feature(pass) => inputs.compile_feature_entry(timeline, pass, state)?,
            AuthoredEntry::Program { entry, operation } => {
                inputs.compile_program_entry(timeline, entry, operation, state)?;
            }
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
        Checks::Contract,
        &crate::FrameEntries::Declared(passes).project(),
        views,
        features,
        registry,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .map_err(|error| match error {
        FrameError::ResourceContract(error) => error,
        other => panic!("invalid test declaration: {other}"),
    })
}

#[cfg(test)]
#[path = "stock_tests.rs"]
mod tests;
