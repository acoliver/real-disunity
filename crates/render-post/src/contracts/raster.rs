#[cfg(feature = "test-support")]
mod paired_stock;
#[cfg(feature = "test-support")]
pub use paired_stock::{StockCopyDraw, StockDraw, StockEncoderWitness};
fn color_attachment(color: &ColorAttachment) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view: &color.view.view,
        depth_slice: None,
        resolve_target: color.resolve.as_ref().map(|view| &view.view),
        ops: wgpu::Operations {
            load: match color.load {
                AttachmentLoad::Load => wgpu::LoadOp::Load,
                AttachmentLoad::ClearColor(value) => wgpu::LoadOp::Clear(value),
                AttachmentLoad::ClearDepth(_) => unreachable!("validated color load"),
            },
            store: color.store,
        },
    }
}
fn depth_attachment(depth: &DepthAttachment) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view: &depth.view.view,
        stencil_ops: stencil_operations(
            depth.view.view.texture().format(),
            depth.view.range().aspect,
            depth.read_only,
            depth.load,
            depth.store,
        ),
        depth_ops: (!depth.read_only).then_some(wgpu::Operations {
            load: match depth.load {
                AttachmentLoad::Load => wgpu::LoadOp::Load,
                AttachmentLoad::ClearDepth(value) => wgpu::LoadOp::Clear(value),
                AttachmentLoad::ClearColor(_) => unreachable!("validated depth load"),
            },
            store: depth.store,
        }),
    }
}

fn stencil_operations(
    format: wgpu::TextureFormat,
    aspect: wgpu::TextureAspect,
    read_only: bool,
    load: AttachmentLoad,
    store: wgpu::StoreOp,
) -> Option<wgpu::Operations<u32>> {
    (!read_only && aspect == wgpu::TextureAspect::All && format.has_stencil_aspect()).then_some(
        wgpu::Operations {
            load: if load == AttachmentLoad::Load {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(0)
            },
            store,
        },
    )
}

use super::encode_times::{self, Step};
use super::validation::TextureAccess;
use super::{
    AccessMode, CheckedBindings, CheckedView, ContractError, ResourceRegistry, ResourceUse, UseKind,
};
use crate::{AttachmentLoad, StageId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RasterId {
    pub stage: StageId,
    pub occurrence: u32,
}
impl RasterId {
    pub const fn new(stage: StageId, occurrence: u32) -> Self {
        Self { stage, occurrence }
    }
}
#[derive(Clone, Debug)]
pub struct ColorAttachment {
    pub view: CheckedView,
    /// Required exactly when loading a prior version.
    pub before: Option<u32>,
    pub load: AttachmentLoad,
    pub store: wgpu::StoreOp,
    pub resolve: Option<CheckedView>,
}
#[derive(Clone, Debug)]
pub struct DepthAttachment {
    pub view: CheckedView,
    pub before: Option<u32>,
    pub load: AttachmentLoad,
    pub store: wgpu::StoreOp,
    pub read_only: bool,
}

impl DepthAttachment {
    /// What a bundle recorded for this attachment must declare to run in its pass.
    pub(super) fn bundle_state(&self) -> wgpu::RenderBundleDepthStencil {
        let texture = self.view.view.texture();
        wgpu::RenderBundleDepthStencil {
            format: self.view.format(),
            depth_read_only: self.read_only,
            stencil_read_only: stencil_operations(
                texture.format(),
                self.view.range().aspect,
                self.read_only,
                self.load,
                self.store,
            )
            .is_none(),
        }
    }
}

/// Indexed MRT attachments and a caller-authored position, independent of enum order.
#[derive(Clone, Debug)]
pub struct RasterPass {
    pub id: RasterId,
    pub colors: Vec<Option<ColorAttachment>>,
    pub depth: Option<DepthAttachment>,
    pub uses: std::sync::Arc<Vec<ResourceUse>>,
    pub bindings: Vec<CheckedBindings>,
}
impl RasterPass {
    pub(super) fn accesses(&self) -> impl Iterator<Item = TextureAccess<'_>> + Clone {
        let colors = self.colors.iter().flatten().flat_map(|color| {
            let attachment = attachment_use(&color.view, color.before, color.load, color.store);
            let resolve = color.resolve.as_ref().map(|view| TextureAccess {
                view,
                before: None,
                access: AccessMode::Write,
                kind: UseKind::Attachment,
                store: true,
            });
            std::iter::once(attachment).chain(resolve)
        });
        let depth = self.depth.iter().map(|depth| {
            let mut usage = attachment_use(&depth.view, depth.before, depth.load, depth.store);
            if depth.read_only {
                usage.access = AccessMode::Read;
            }
            usage
        });
        self.uses
            .iter()
            .map(TextureAccess::from)
            .chain(colors)
            .chain(depth)
    }
    fn validate_writes(&self, encoder: &wgpu::CommandEncoder) -> Result<(), ContractError> {
        for usage in self.accesses() {
            usage.view.retain_lease(encoder)?;
        }
        super::capture::validate_writes(
            encoder,
            self.accesses()
                .filter(|usage| usage.access != AccessMode::Read)
                .map(|usage| super::capture::write_key(usage.view.allocation())),
        )
    }
    pub(super) fn encode_named(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        label: &str,
        draw: impl FnOnce(&mut DrawsLivePass<'_, '_, '_>),
    ) {
        let pass_begin_time = encode_times::measure(Step::PassBegin);
        let colors: Vec<_> = self
            .colors
            .iter()
            .map(|color| color.as_ref().map(color_attachment))
            .collect();
        let depth = self.depth.as_ref().map(depth_attachment);
        let descriptor = wgpu::RenderPassDescriptor {
            label: Some(label),
            timestamp_writes: stamp.map(crate::timing::Stamp::render),
            color_attachments: &colors,
            depth_stencil_attachment: depth,
            ..Default::default()
        };
        let opened = DrawsOpenedRaster::new(self, &descriptor);
        super::encode_stats::add(super::encode_stats::Count::PassesBegun, 1);
        let mut pass = encoder.begin_render_pass(&descriptor);
        drop(pass_begin_time);
        let pass_draws_time = encode_times::measure(Step::PassDraws);
        for (index, bindings) in (0_u32..).zip(&self.bindings) {
            pass.set_bind_group(index, bindings.group(), bindings.dynamic_offsets());
        }
        let mut state = super::pass_state::PassState::new();
        draw(&mut DrawsLivePass::new(&mut pass, &opened, &mut state));
        drop(pass_draws_time);
        let pass_end_time = encode_times::measure(Step::PassEnd);
        drop(pass);
        drop(pass_end_time);
    }

    #[cfg(feature = "test-support")]
    fn encode_stock_named(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        label: &str,
        entry: crate::PassEntry,
        draw: impl FnOnce(StockDraw<'_, '_, '_>),
    ) {
        let colors: Vec<_> = self
            .colors
            .iter()
            .map(|color| color.as_ref().map(color_attachment))
            .collect();
        let depth = self.depth.as_ref().map(depth_attachment);
        let descriptor = wgpu::RenderPassDescriptor {
            label: Some(label),
            timestamp_writes: stamp.map(crate::timing::Stamp::render),
            color_attachments: &colors,
            depth_stencil_attachment: depth,
            ..Default::default()
        };
        let opened = paired_stock::OpenedRaster::new(self, &descriptor, encoder);
        let mut pass = encoder.begin_render_pass(&descriptor);
        for (index, bindings) in (0_u32..).zip(&self.bindings) {
            pass.set_bind_group(index, bindings.group(), bindings.dynamic_offsets());
        }
        draw(StockDraw::new(&mut pass, &opened, entry));
    }
}

struct DrawsOpenedRaster<'a> {
    #[cfg(feature = "test-support")]
    checked: &'a RasterPass,
    #[cfg(feature = "test-support")]
    descriptor: &'a wgpu::RenderPassDescriptor<'a>,
    #[cfg(feature = "test-support")]
    proof: OpenedRasterProof,
    #[cfg(not(feature = "test-support"))]
    marker: std::marker::PhantomData<&'a ()>,
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy)]
pub(super) struct OpenedRasterProof {
    private: (),
}

impl<'a> DrawsOpenedRaster<'a> {
    fn new(checked: &'a RasterPass, descriptor: &'a wgpu::RenderPassDescriptor<'a>) -> Self {
        #[cfg(feature = "test-support")]
        {
            Self {
                checked,
                descriptor,
                proof: OpenedRasterProof { private: () },
            }
        }
        #[cfg(not(feature = "test-support"))]
        {
            let _ = (checked, descriptor);
            Self {
                marker: std::marker::PhantomData,
            }
        }
    }
}

pub(super) struct DrawsLivePass<'draw, 'opened, 'pass> {
    pass: &'draw mut wgpu::RenderPass<'pass>,
    opened: &'opened DrawsOpenedRaster<'opened>,
    state: &'draw mut super::pass_state::PassState,
}

impl<'draw, 'opened, 'pass> DrawsLivePass<'draw, 'opened, 'pass> {
    fn new(
        pass: &'draw mut wgpu::RenderPass<'pass>,
        opened: &'opened DrawsOpenedRaster<'opened>,
        state: &'draw mut super::pass_state::PassState,
    ) -> Self {
        Self {
            pass,
            opened,
            state,
        }
    }

    pub(super) fn reborrow(&mut self) -> DrawsLivePass<'_, '_, 'pass> {
        DrawsLivePass {
            pass: &mut *self.pass,
            opened: self.opened,
            state: &mut *self.state,
        }
    }

    /// The raw pass, for recording this state knows nothing of: it forgets what the pass holds.
    pub(super) fn pass_mut(&mut self) -> &mut wgpu::RenderPass<'pass> {
        self.state.forget_all();
        self.pass
    }

    pub(super) fn encode_draw(&mut self, draw: &super::CheckedDraw) {
        draw.encode_commands(self.pass, self.state);
    }

    /// Sets what a bundled run changes and executes the bundle, which clears the pipeline, groups
    /// and buffers the pass holds.
    pub(super) fn execute_bundle(
        &mut self,
        changes: &super::draw_bundles::Changes,
        bundle: &wgpu::RenderBundle,
    ) {
        changes.set(self.pass, self.state);
        self.pass.execute_bundles([bundle]);
        self.state.forget_bundled();
    }

    #[cfg(feature = "test-support")]
    pub(super) fn provenance(&self) -> super::operations::LiveDrawPass {
        let () = self.opened.proof.private;
        super::operations::LiveDrawPass::from_opened(
            self.opened.checked,
            self.opened.descriptor,
            self.opened.proof,
        )
    }
}

fn attachment_use(
    view: &CheckedView,
    before: Option<u32>,
    load: AttachmentLoad,
    store: wgpu::StoreOp,
) -> TextureAccess<'_> {
    TextureAccess {
        view,
        before,
        access: if load == AttachmentLoad::Load {
            AccessMode::ReadWrite
        } else {
            AccessMode::Write
        },
        kind: UseKind::Attachment,
        store: store == wgpu::StoreOp::Store,
    }
}

/// A validated snapshot. Generation checks are repeated before any encoding.
pub struct CompiledRaster {
    pub(super) passes: Vec<RasterPass>,
    pub(super) labels: Vec<String>,
}
/// One entry of a stock schedule: a raster pass, or a compute pass with no attachments.
pub(crate) enum StockPass {
    Raster(Box<RasterPass>),
    Compute(StockCompute),
    Program(usize),
}

/// A compute pass of a stock schedule: what it samples and the storage writes it makes.
pub(crate) struct StockCompute {
    #[cfg(test)]
    pub(super) id: RasterId,
    pub(super) uses: Vec<ResourceUse>,
}
impl StockCompute {
    /// Retains the leases of what the pass uses and offers each write to the capture the frame
    /// belongs to, as a raster pass's are.
    fn validate_writes(&self, encoder: &wgpu::CommandEncoder) -> Result<(), ContractError> {
        for usage in &self.uses {
            usage.view.retain_lease(encoder)?;
        }
        super::capture::validate_writes(
            encoder,
            self.uses
                .iter()
                .filter(|usage| usage.access != AccessMode::Read)
                .map(|usage| super::capture::write_key(usage.view.allocation())),
        )
    }
}
#[cfg(test)]
impl StockPass {
    pub(super) fn id(&self) -> RasterId {
        match self {
            Self::Raster(pass) => pass.id,
            Self::Compute(pass) => pass.id,
            Self::Program(_) => unreachable!("test stock identity"),
        }
    }
}

/// Stock schedules select a geometry identity at encode time, without owned labels.
pub(crate) struct StockRaster {
    pub(super) programs: Vec<super::operations::ProgramEntry>,
    pub(super) program_accesses: Option<std::sync::Arc<Vec<super::operation_validation::Accesses>>>,
    pub(super) passes: Vec<StockPass>,
    /// The copy and storage writes the frame's preparation makes before the first pass.
    pub(super) prepared: Vec<ResourceUse>,
    /// What each pass samples, at the pass's index, with the subresource each read declares.
    pub(super) reads: Vec<Vec<crate::SampledRead>>,
    pub(crate) native_outputs: Vec<(usize, crate::ResourceRef, crate::frame::Product)>,
}
impl StockRaster {
    pub(crate) fn preflight_programs(
        &self,
        schedule: crate::FrameEntries<'_>,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), ContractError> {
        for (pass, work) in self.passes.iter().zip(schedule.ordered()) {
            if let (StockPass::Program(index), crate::AuthoredEntry::Program { operation, .. }) =
                (pass, work)
            {
                self.programs[*index].validate_writes(
                    operation,
                    encoder,
                    self.program_accesses.as_deref().map(Vec::as_slice),
                )?;
            }
        }
        super::leases::hold_staged(
            encoder,
            self.programs
                .iter()
                .filter_map(super::operations::ProgramEntry::staged),
        )
    }

    pub(crate) fn encode_program(
        &self,
        index: usize,
        (operation, context): (&super::TypedOperation, &crate::DrawContext),
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        #[cfg(feature = "test-support")] trace: Option<&mut super::ProgramTrace<'_>>,
    ) -> Result<(), ContractError> {
        let Some(StockPass::Program(program_index)) = self.passes.get(index) else {
            return Err(ContractError::Pipeline);
        };
        let program = &self.programs[*program_index];
        #[cfg(feature = "test-support")]
        let trace = match trace {
            Some(trace) => {
                let rows = self.program_accesses.as_deref().map(Vec::as_slice);
                Some((program.traced_accesses(rows)?, trace))
            }
            None => None,
        };
        program.encode(
            (operation, context),
            encoder,
            stamp,
            #[cfg(feature = "test-support")]
            trace,
        );
        Ok(())
    }

    /// What each pass samples, at the pass's index in the frame's passes.
    pub(crate) fn sampled_reads(&self) -> &[Vec<crate::SampledRead>] {
        &self.reads
    }
    /// The version each prepared write makes, in the order of the frame's views.
    #[cfg(test)]
    pub(crate) fn prepared_versions(&self) -> Vec<u32> {
        self.prepared
            .iter()
            .map(|usage| usage.view.version())
            .collect()
    }
    /// Retains the leases of what the plan's compute passes use and offers their writes to the
    /// capture the frame belongs to, before any feature commits. `passes` omits the program
    /// operations scheduled between them, and a `completed` pass offered its writes when the
    /// geometry prefix encoded it.
    pub(crate) fn validate_compute_writes(
        &self,
        encoder: &wgpu::CommandEncoder,
        passes: &[crate::PassDeclaration],
        completed: &[crate::PassEntry],
    ) -> Result<(), ContractError> {
        let declared = self
            .passes
            .iter()
            .filter(|stock| !matches!(stock, StockPass::Program(_)));
        for (declaration, stock) in passes.iter().zip(declared) {
            if declaration.compute.is_some()
                && !completed.contains(&declaration.entry())
                && let StockPass::Compute(compute) = stock
            {
                compute.validate_writes(encoder)?;
            }
        }
        Ok(())
    }

    /// Retains the leases of what the frame's preparation writes and offers each write to the
    /// capture the frame belongs to, as a pass's writes are offered before it is encoded.
    pub(crate) fn validate_prepared_writes(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), ContractError> {
        for usage in &self.prepared {
            usage.view.retain_lease(encoder)?;
        }
        super::capture::validate_writes(
            encoder,
            self.prepared
                .iter()
                .map(|usage| super::capture::write_key(usage.view.allocation())),
        )
    }
    /// The checked view of every color attachment, pass by pass.
    #[cfg(test)]
    pub(crate) fn color_views(&self) -> Vec<&CheckedView> {
        self.raster_passes()
            .flat_map(|pass| pass.colors.iter().flatten().map(|color| &color.view))
            .collect()
    }
    /// The checked view of every sampled read, pass by pass.
    #[cfg(test)]
    pub(crate) fn sampled_views(&self) -> Vec<&CheckedView> {
        self.raster_passes()
            .flat_map(|pass| pass.uses.iter().map(|usage| &usage.view))
            .collect()
    }
    /// The raster passes of the schedule, which are the ones that attach colors and sample.
    #[cfg(test)]
    fn raster_passes(&self) -> impl Iterator<Item = &RasterPass> {
        self.passes.iter().filter_map(|pass| match pass {
            StockPass::Raster(pass) => Some(&**pass),
            StockPass::Compute(_) | StockPass::Program(_) => None,
        })
    }
    #[cfg(test)]
    pub(crate) fn ids(&self) -> impl Iterator<Item = RasterId> + '_ {
        self.passes.iter().map(StockPass::id)
    }
    /// Each pass's depth (before, attached) versions, for read-only version tests.
    #[cfg(test)]
    pub(crate) fn depth_versions(&self) -> Vec<Option<(Option<u32>, u32)>> {
        self.passes
            .iter()
            .map(|pass| match pass {
                StockPass::Raster(pass) => pass
                    .depth
                    .as_ref()
                    .map(|depth| (depth.before, depth.view.version())),
                StockPass::Compute(_) | StockPass::Program(_) => None,
            })
            .collect()
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn encode_stock_pass(
        &self,
        index: usize,
        entry: crate::PassEntry,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        draw: impl FnOnce(StockDraw<'_, '_, '_>),
    ) -> Result<(), ContractError> {
        let StockPass::Raster(pass) = &self.passes[index] else {
            unreachable!("{entry} is a compute pass, which the executor records as one");
        };
        pass.validate_writes(encoder)?;
        let label = crate::PassId::Geometry(entry).encoder_label();
        pass.encode_stock_named(encoder, stamp, label.as_ref(), entry, draw);
        Ok(())
    }

    #[cfg(not(feature = "test-support"))]
    pub(crate) fn encode_stock_pass(
        &self,
        index: usize,
        entry: crate::PassEntry,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) -> Result<(), ContractError> {
        let StockPass::Raster(pass) = &self.passes[index] else {
            unreachable!("{entry} is a compute pass, which the executor records as one");
        };
        pass.validate_writes(encoder)?;
        let label = crate::PassId::Geometry(entry).encoder_label();
        pass.encode_named(encoder, stamp, label.as_ref(), |render| {
            draw(render.pass_mut());
        });
        Ok(())
    }

    /// Opens compute pass `index` of the schedule, labelled and timed as a geometry pass of
    /// `entry`, after offering its writes to the frame's capture, and lets `record` record into
    /// it.
    ///
    /// # Errors
    /// The capture's refusal of a write it does not own.
    pub(crate) fn encode_stock_compute(
        &self,
        index: usize,
        entry: crate::PassEntry,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        record: impl FnOnce(&mut wgpu::ComputePass<'_>),
    ) -> Result<(), crate::FrameError> {
        let StockPass::Compute(compute) = &self.passes[index] else {
            unreachable!("{entry} is a render pass, which the executor encodes as one");
        };
        compute.validate_writes(encoder)?;
        let label = crate::PassId::Geometry(entry).encoder_label();
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label.as_ref()),
            timestamp_writes: stamp.map(crate::timing::Stamp::compute),
        });
        record(&mut pass);
        Ok(())
    }
}
impl CompiledRaster {
    pub fn ids(&self) -> impl Iterator<Item = RasterId> + '_ {
        self.passes.iter().map(|pass| pass.id)
    }
    pub fn encode(
        &self,
        registry: &ResourceRegistry,
        encoder: &mut wgpu::CommandEncoder,
        mut draw: impl FnMut(RasterId, &mut wgpu::RenderPass<'_>),
    ) -> Result<(), ContractError> {
        for pass in &self.passes {
            pass.validate_writes(encoder)?;
            for usage in pass.accesses() {
                registry.check_view(usage.view)?;
            }
            for bindings in &pass.bindings {
                bindings.validate(registry, pass)?;
            }
        }
        for (pass, label) in self.passes.iter().zip(&self.labels) {
            pass.encode_named(encoder, None, label, |render| {
                draw(pass.id, render.pass_mut());
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod stencil_tests {
    use super::*;
    #[test]
    fn ownership_is_cleared_and_loaded_with_depth_and_not_used_by_read_only_views() {
        use wgpu::{TextureAspect as A, TextureFormat as F};
        let seed = stencil_operations(
            F::Depth32FloatStencil8,
            A::All,
            false,
            AttachmentLoad::ClearDepth(1.0),
            wgpu::StoreOp::Store,
        )
        .unwrap();
        assert_eq!(seed.load, wgpu::LoadOp::Clear(0));
        assert_eq!(seed.store, wgpu::StoreOp::Store);
        let consume = stencil_operations(
            F::Depth32FloatStencil8,
            A::All,
            false,
            AttachmentLoad::Load,
            wgpu::StoreOp::Store,
        )
        .unwrap();
        assert_eq!(consume.load, wgpu::LoadOp::Load);
        for (format, aspect, read_only) in [
            (F::Depth32Float, A::All, false),
            (F::Depth32FloatStencil8, A::DepthOnly, false),
            (F::Depth32FloatStencil8, A::All, true),
        ] {
            assert!(
                stencil_operations(
                    format,
                    aspect,
                    read_only,
                    AttachmentLoad::Load,
                    wgpu::StoreOp::Store
                )
                .is_none()
            );
        }
    }
}
