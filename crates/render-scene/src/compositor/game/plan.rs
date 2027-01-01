//! Placing a game's passes in the frame's pass list.
use super::plan_memo;
use super::snapshots::SnapshotReads;
use super::targets::GameTargets;
use crate::compositor::pass_plan::OpaqueRouting;
use std::collections::HashSet;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, FeaturePass, FrameError, FrameState,
    GameFeatureId, GameOrder, GamePassId, PassDeclaration, PassEntry, PassSlot, PlanningViews,
    ResourceRef,
};

/// One colour output of a game pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorOutput {
    /// One mip of one layer of a declared target, named with
    /// [`TargetDeclaration::mip`](super::TargetDeclaration::mip) (`layer(n)` is mip 0, which is the
    /// only mip of a target without a chain). The pass attaches that single mip, opens with its
    /// extent (the target's extent halved `mip` times, at least one texel) and clears it to zero,
    /// unless the mip already holds contents (written earlier in the frame, or kept from a submitted
    /// frame), which it keeps.
    Target(ResourceRef),
    /// The frame's colour. The first pass to write it clears it to the frame's clear colour; Opaque
    /// then loads what the game's passes left, so the stock objects draw over it. A pass after
    /// Opaque loads it, and at [`FrameState::Final`] it holds everything the frame lit, which
    /// the pass draws over with the blend state of its draws. A depth-prefix pass cannot write
    /// this output.
    Frame,
    /// A colour product of the frame's depth/normal prepass, named by its resource, such as
    /// [`FrameProduct::normals`](crate::frame::metadata::FrameProduct::normals) (view-space
    /// normal in `rgb`, coverage in `a`), the reflection material when reflections are installed,
    /// or a shadow receiver output. The pass loads what the prepass wrote and stores what it
    /// adds, with the prepass's own attachment (format, extent, samples), so the stock passes
    /// that read the product see it. This output is available only to depth-prefix passes. The
    /// planner refuses a product the frame's prepass does not write.
    Prepass(ResourceRef),
}

/// How a game pass attaches the frame's depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DepthAccess {
    /// Tests and writes the frame's depth. The first pass to write it clears it; Opaque then
    /// loads it, so stock objects are depth-tested against what the game drew. A depth-prefix
    /// pass loads the prepass depth and completes the prefix with its writes.
    ReadWrite,
    /// Tests against depth that an earlier pass completed, writing none.
    ReadOnly,
    /// As [`Self::ReadOnly`], and the pass also samples the same depth as a texture, as soft
    /// particles and decals do: they test against the depth and fade with the distance to it.
    /// The plan lists the depth among the pass's reads, so the frame orders it after the depth's
    /// writers, and [`PassTarget::sampled_depth`](super::PassTarget::sampled_depth) lends the
    /// sampled view. A pass that writes depth cannot sample it: listing the frame's depth in
    /// [`GamePassSpec::sampling_frame`] of a [`Self::ReadWrite`] pass is refused at planning with
    /// [`FrameError::AttachmentHazard`] naming the depth.
    ReadOnlySampled,
}

/// A game pass: what it writes and which declared targets it samples.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GamePassSpec {
    /// Stable identity for this pass, including its feature, pass name and index.
    pub id: GamePassId,
    /// The frame state after which this pass runs; depth-prefix passes have no state.
    pub state: Option<FrameState>,
    /// Features whose passes this pass follows.
    pub over: Vec<GameFeatureId>,
    /// Whether this depth-prefix pass follows the stock G-buffer pass.
    pub over_stock_gbuffer: bool,
    /// The colour attachments in location order. The first is the pass's colour, the rest its
    /// additional colours.
    pub colors: Vec<ColorOutput>,
    /// How the pass attaches the frame's depth, and whether it also samples it
    /// ([`DepthAccess::ReadOnlySampled`]). `None` attaches no depth.
    pub depth: Option<DepthAccess>,
    /// A declared depth target that replaces the source pass's depth.
    pub depth_target: Option<(ResourceRef, DepthAccess)>,
    /// Layers of declared targets the pass samples. A read of a layer is a read of every mip of
    /// it, which the target's sampled view covers. Each mip must be written by an earlier pass or
    /// the preparation of the frame, or hold kept contents; a read of a mip nothing writes is
    /// refused at planning by the target's name and the mip. A pass that renders into a mip of a
    /// target may not read the layer: it reads the mips it samples with [`Self::mip_reads`].
    pub reads: Vec<ResourceRef>,
    /// Single mips of declared targets the pass samples, each a read of exactly that
    /// (layer, mip): the frame orders the pass after the writer of that mip and of no other, so
    /// the pass may write another mip of the same texture.
    pub mip_reads: Vec<ResourceRef>,
    /// Stock products of the frame the pass samples through a view a frame handle lends, such as
    /// [`FrameOcclusion::read`](super::FrameOcclusion::read). They attach nothing; frame
    /// validation refuses the frame when no earlier pass of it produces them.
    pub frame_reads: Vec<ResourceRef>,
    /// The frame's opaque snapshots the pass samples. Each must be one the factory declared in
    /// [`GameFeatureFactory::snapshot_reads`](super::GameFeatureFactory::snapshot_reads). The frame
    /// records the snapshots the passes declare and orders every reader after their writers. A
    /// pass that samples opaque snapshots must run at or after [`FrameState::OverSnapshots`]. A
    /// pass that samples post-water depth must run at [`FrameState::OverTransparency`] or later. An
    /// earlier state is refused with
    /// [`GraphError::ReadBeforeWriter`](worldrunner_render_post::GraphError::ReadBeforeWriter).
    pub snapshots: SnapshotReads,
}

impl GamePassSpec {
    /// Creates a pass specification with the given identity and no declared attachments or reads.
    pub fn new(id: GamePassId) -> Self {
        Self {
            id,
            state: None,
            over: Vec::new(),
            over_stock_gbuffer: false,
            colors: Vec::new(),
            depth: None,
            depth_target: None,
            reads: Vec::new(),
            mip_reads: Vec::new(),
            frame_reads: Vec::new(),
            snapshots: SnapshotReads::NONE,
        }
    }

    pub fn entry(&self) -> PassEntry {
        PassEntry::new(PassSlot::Game(self.id))
    }

    /// Places this pass after the given frame state.
    #[must_use]
    pub fn at(mut self, state: FrameState) -> Self {
        self.state = Some(state);
        self
    }

    /// Places this pass after all passes from the given feature.
    #[must_use]
    pub fn over(mut self, feature: GameFeatureId) -> Self {
        self.over.push(feature);
        self
    }

    /// Places this depth-prefix pass after the stock G-buffer pass.
    #[must_use]
    pub fn over_stock_gbuffer(mut self) -> Self {
        self.over_stock_gbuffer = true;
        self
    }

    #[must_use]
    pub fn writing(mut self, colors: impl IntoIterator<Item = ColorOutput>) -> Self {
        self.colors.extend(colors);
        self
    }

    #[must_use]
    pub fn with_depth(mut self, depth: DepthAccess) -> Self {
        self.depth = Some(depth);
        self.depth_target = None;
        self
    }

    /// Attaches a declared depth target instead of the source pass's depth.
    ///
    /// The first pass of a frame that attaches it with [`DepthAccess::ReadWrite`] clears it to
    /// 1.0; a later one loads what earlier passes wrote. The read-only accesses always load. Its
    /// size and sample count must match the pass's colour outputs, prepass products excepted.
    #[must_use]
    pub fn with_depth_target(mut self, resource: ResourceRef, access: DepthAccess) -> Self {
        self.depth = None;
        self.depth_target = Some((resource, access));
        self
    }

    #[must_use]
    pub fn reading(mut self, reads: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.reads.extend(reads);
        self
    }

    /// Samples exactly these (layer, mip) subresources, named with
    /// [`TargetDeclaration::mip`](super::TargetDeclaration::mip), instead of every mip of their
    /// layers.
    #[must_use]
    pub fn reading_mips(mut self, mips: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.mip_reads.extend(mips);
        self
    }

    /// Adds stock products of the frame the pass samples; see [`Self::frame_reads`].
    #[must_use]
    pub fn sampling_frame(mut self, reads: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.frame_reads.extend(reads);
        self
    }

    /// Declares that the pass samples the frame's opaque snapshots `reads`.
    #[must_use]
    pub fn reading_snapshots(mut self, reads: SnapshotReads) -> Self {
        self.snapshots = self.snapshots.union(reads);
        self
    }
}

/// What the planning walk computes for one pass: the declaration it lists, the views of the
/// targets it attaches and samples, and the feature pass that draws in it. The views carry the
/// written state the frame started with, so a pass that samples a target a submitted frame wrote
/// finds its contents in the frame's binding table.
#[derive(Clone)]
pub(super) struct PlannedPass {
    declared: PassDeclaration,
    views: Vec<AttachmentView>,
    feature: FeaturePass,
}

impl PlannedPass {
    /// Adds the plan to the frame: its views to the binding table, then its pass to the list.
    ///
    /// # Errors
    /// [`FrameError::AttachmentHazard`] when the table already names one of the views with
    /// another texture; nothing is added then.
    pub(super) fn place(
        self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeaturePass, FrameError> {
        views.extend_checked(self.views)?;
        passes.push(self.declared);
        Ok(self.feature)
    }
}

impl GameTargets {
    /// Adds the pass `spec` describes to the frame's pass list and the views it names to the
    /// binding table, and returns the declaration of the feature that draws in it.
    ///
    /// Call this from [`FrameFeature::plan`](worldrunner_render_post::FrameFeature::plan), once
    /// for each pass of the feature, and return the passes' declarations together. The frame
    /// orders the list, and loads what an earlier pass left in an attachment that a later pass
    /// of the game or Opaque would otherwise clear.
    ///
    /// The target set determines whether this pass belongs to the depth prefix. Prefix passes
    /// use the prepass attachments. Other passes use the selected Opaque attachments.
    /// Without stock mesh alpha, the selected Opaque entry may have a nonzero occurrence.
    ///
    /// Passes of one feature retain their listed order when they share a resource. `.over`
    /// orders this pass after named-feature passes only when they share a resource or relevant
    /// dependency. Reads and writes order the remaining passes.
    /// A pass that writes the frame's colour or depth outside the prefix must declare a state.
    ///
    /// The walk also refuses a pass whose colour outputs differ in size or sample count:
    /// wgpu draws every colour attachment of one pass at one viewport.
    ///
    /// # Errors
    /// [`FrameError::MissingPass`] when the required Opaque pass is absent or ambiguous, or when
    /// a depth-prefix plan has no depth prepass.
    /// [`FrameError::AttachmentContract`] when the pass has no attachment, the selected Opaque
    /// attachments conflict with stock mesh alpha, or a named depth differs in size or sample
    /// count from a non-prepass colour output.
    /// [`FrameError::AttachmentView`] for an undeclared target, layer or depth target, a copy
    /// target used as a colour output, a prepass product that is missing or written outside the
    /// depth prefix, or a depth target with a non-depth format.
    /// [`FrameError::AttachmentHazard`] when a target aliases another frame attachment, or the
    /// pass samples a resource it also writes, such as one mip of a layer it reads whole.
    /// [`FrameError::UnsupportedEffect`] when the pass writes the frame colour in the depth
    /// prefix, or requests `over_stock_gbuffer` outside the prefix.
    /// [`FrameError::FeaturePreparation`] when the pass reads snapshots its factory did not
    /// declare.
    /// Frame planning refuses a sampled resource with no writer with
    /// [`FrameError::MissingProducer`]. The ordering graph can refuse unordered writes, reads
    /// before their writers, cycles, unmet `.over` declarations, a state on a prefix pass, or a
    /// frame-colour or frame-depth writer without a state. It reports these as
    /// [`worldrunner_render_post::GraphError`].
    pub fn plan_pass(
        &self,
        spec: &GamePassSpec,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeaturePass, FrameError> {
        plan_memo::plan_pass(self, spec, passes, views)
    }

    /// The planning walk itself, which [`Self::plan_pass`] runs only when its memo holds no plan
    /// for this spec, source attachments and target state. It changes nothing: what it returns is
    /// placed in the frame by [`PlannedPass::place`].
    pub(super) fn plan_pass_uncached(
        &self,
        spec: &GamePassSpec,
        source: &PassDeclaration,
    ) -> Result<PlannedPass, FrameError> {
        let prefix = self.depth_prefix();
        if spec.over_stock_gbuffer && !prefix {
            return Err(FrameError::UnsupportedEffect(
                "over_stock_gbuffer requires a depth-prefix pass",
            ));
        }
        let mut pass = PassDeclaration::new(PassSlot::Game(spec.id));
        let mut added = Vec::new();
        let mut colors = Vec::new();
        for output in &spec.colors {
            colors.push(self.color_attachment(spec, *output, source, prefix, &mut added)?);
        }
        // A pass whose colour outputs have different sizes or sample counts cannot open:
        // wgpu draws every colour attachment of one pass at one viewport. A mixed-size MRT
        // (e.g. a HalfFrame target beside a Frame target) is refused here, before any draw.
        // The frame's prepass products are exempt only for the outputs that are prepass
        // products themselves: they carry the prepass's own extents, and the prepass itself
        // opens with them (see `prefix_tests`). A non-prepass output of a different size
        // beside them is still refused.
        let mut non_prepass = Vec::new();
        for (output, color) in spec.colors.iter().zip(&colors) {
            if !matches!(output, ColorOutput::Prepass(_)) {
                non_prepass.push(color.clone());
            }
        }
        if non_prepass.len() > 1
            && non_prepass.iter().any(|color| {
                color.size != non_prepass[0].size || color.samples != non_prepass[0].samples
            })
        {
            return Err(FrameError::AttachmentContract(spec.entry()));
        }
        let mut colors = colors.into_iter();
        pass.color = colors.next();
        pass.additional_colors = colors.collect();
        let depth = if let Some((resource, access)) = spec.depth_target {
            let view = self.view(resource)?;
            if !view.format().is_depth_stencil_format()
                || !view
                    .texture()
                    .usage()
                    .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            {
                return Err(FrameError::AttachmentView(resource));
            }
            added.push(view.clone());
            Some(target_depth_attachment(resource, access, &view))
        } else {
            spec.depth
                .map(|access| depth_attachment(spec, access, source, prefix))
                .transpose()?
        };
        if spec.depth_target.is_some()
            && let Some(depth) = depth.as_ref()
            && non_prepass
                .iter()
                .any(|color| depth.size != color.size || depth.samples != color.samples)
        {
            return Err(FrameError::AttachmentContract(spec.entry()));
        }
        let sampled_depth = sampled_depth(spec, depth.as_ref())?;
        pass.depth = depth;
        let mut reads = self.subresource_reads(&spec.reads, &spec.mip_reads);
        for resource in &reads {
            added.push(self.view(*resource)?);
        }
        self.check_snapshot_reads(spec.entry(), spec.snapshots)?;
        let feature = feature_pass(&pass)?;
        reads.extend(sampled_depth);
        reads.extend(spec.frame_reads.iter().copied());
        reads.extend(spec.snapshots.resources());
        // Refused here, before the ordering graph can report another read of the same pass.
        let written = pass.written();
        if let Some(read) = reads
            .iter()
            .find(|read| written.iter().any(|(resource, _)| resource == *read))
        {
            return Err(FrameError::AttachmentHazard(*read));
        }
        pass.game = Some(GameOrder {
            prefix,
            over_stock_gbuffer: spec.over_stock_gbuffer,
            state: spec.state,
            over: spec.over.clone(),
            reads: reads.clone(),
        });
        Ok(PlannedPass {
            declared: pass,
            views: added,
            feature: FeaturePass { reads, ..feature },
        })
    }

    /// The subresources a pass samples: every mip of each layer of `layers`, then the single
    /// mips of `mips`, once each.
    pub(super) fn subresource_reads(
        &self,
        layers: &[ResourceRef],
        mips: &[ResourceRef],
    ) -> Vec<ResourceRef> {
        let mut reads = Vec::new();
        let mut seen = HashSet::new();
        for resource in layers {
            let (first, last) = match self.mips(resource.name) {
                Some(count) if resource.mip < count => (0, count - 1),
                // Leave invalid reads intact for the view check to refuse by resource.
                _ => (resource.mip, resource.mip),
            };
            reads.extend(
                (first..=last)
                    .map(|mip| ResourceRef { mip, ..*resource })
                    .filter(|&read| seen.insert(read)),
            );
        }
        reads.extend(mips.iter().copied().filter(|&mip| seen.insert(mip)));
        reads
    }

    /// Refuses a pass `entry` that reads snapshots its factory did not declare.
    pub(super) fn check_snapshot_reads(
        &self,
        entry: PassEntry,
        reads: SnapshotReads,
    ) -> Result<(), FrameError> {
        if self.snapshot_reads().covers(reads) {
            return Ok(());
        }
        Err(FrameError::FeaturePreparation {
            feature: "frame snapshots",
            reason: format!(
                "pass {entry} reads {reads:?}, but its factory declared {:?} in snapshot_reads",
                self.snapshot_reads()
            ),
        })
    }

    /// Returns the stock pass whose attachments the target set requires: the depth/normal
    /// prepass for a depth-prefix plan, or Opaque for an ordinary plan.
    pub(super) fn source_pass<'a>(
        &self,
        passes: &'a [PassDeclaration],
    ) -> Result<&'a PassDeclaration, FrameError> {
        if !self.depth_prefix() {
            return Ok(OpaqueRouting::new(passes, None).select()?.pass);
        }
        let slot = PassSlot::DepthNormalPrepass;
        passes
            .iter()
            .find(|pass| pass.slot == slot)
            .ok_or(FrameError::MissingPass(PassEntry::new(slot)))
    }

    fn color_attachment(
        &self,
        spec: &GamePassSpec,
        output: ColorOutput,
        source: &PassDeclaration,
        in_prefix: bool,
        added: &mut Vec<AttachmentView>,
    ) -> Result<AttachmentDeclaration, FrameError> {
        match output {
            ColorOutput::Target(resource) => {
                let view = self.view(resource)?;
                if !view
                    .texture()
                    .usage()
                    .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
                {
                    return Err(FrameError::AttachmentView(resource));
                }
                let declaration = AttachmentDeclaration {
                    resource,
                    format: view.format(),
                    size: view.size(),
                    samples: 1,
                    load: if view.retained() {
                        AttachmentLoad::Load
                    } else {
                        AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT)
                    },
                    store: wgpu::StoreOp::Store,
                    read_only: false,
                };
                added.push(view);
                Ok(declaration)
            }
            ColorOutput::Frame if in_prefix => Err(FrameError::UnsupportedEffect(
                "a depth-prefix pass cannot write the frame's colour",
            )),
            ColorOutput::Frame => source
                .color
                .clone()
                .ok_or(FrameError::AttachmentContract(spec.entry())),
            ColorOutput::Prepass(resource) if !in_prefix => {
                Err(FrameError::AttachmentView(resource))
            }
            ColorOutput::Prepass(resource) => source
                .color
                .iter()
                .chain(&source.additional_colors)
                .find(|attachment| attachment.resource == resource)
                .map(|attachment| AttachmentDeclaration {
                    load: AttachmentLoad::Load,
                    store: wgpu::StoreOp::Store,
                    read_only: false,
                    ..attachment.clone()
                })
                .ok_or(FrameError::AttachmentView(resource)),
        }
    }
}

/// The frame's depth attached by the pass: loaded in the depth prefix and cleared by the first
/// writer elsewhere.
fn depth_attachment(
    spec: &GamePassSpec,
    access: DepthAccess,
    source: &PassDeclaration,
    in_prefix: bool,
) -> Result<AttachmentDeclaration, FrameError> {
    let frame = source
        .depth
        .clone()
        .ok_or(FrameError::AttachmentContract(spec.entry()))?;
    Ok(match access {
        DepthAccess::ReadWrite => AttachmentDeclaration {
            load: if in_prefix {
                AttachmentLoad::Load
            } else {
                AttachmentLoad::ClearDepth(1.0)
            },
            store: wgpu::StoreOp::Store,
            read_only: false,
            ..frame
        },
        DepthAccess::ReadOnly | DepthAccess::ReadOnlySampled => AttachmentDeclaration {
            load: AttachmentLoad::Load,
            store: wgpu::StoreOp::Store,
            read_only: true,
            ..frame
        },
    })
}

fn target_depth_attachment(
    resource: ResourceRef,
    access: DepthAccess,
    view: &AttachmentView,
) -> AttachmentDeclaration {
    let load = match access {
        DepthAccess::ReadWrite => AttachmentLoad::ClearDepth(1.0),
        DepthAccess::ReadOnly | DepthAccess::ReadOnlySampled => AttachmentLoad::Load,
    };
    AttachmentDeclaration {
        resource,
        format: view.format(),
        size: view.size(),
        samples: 1,
        load,
        store: wgpu::StoreOp::Store,
        read_only: access != DepthAccess::ReadWrite,
    }
}

/// The depth `spec`'s pass samples in the same pass it attaches `depth`: the depth itself for
/// [`DepthAccess::ReadOnlySampled`], nothing otherwise.
///
/// # Errors
/// [`FrameError::AttachmentHazard`] naming the depth when a pass that writes it also lists it
/// in its frame reads: one pass cannot write a depth and sample it.
fn sampled_depth(
    spec: &GamePassSpec,
    depth: Option<&AttachmentDeclaration>,
) -> Result<Option<ResourceRef>, FrameError> {
    let Some(depth) = depth else {
        return Ok(None);
    };
    if !depth.read_only && spec.frame_reads.contains(&depth.resource) {
        return Err(FrameError::AttachmentHazard(depth.resource));
    }
    let access = spec.depth_target.map(|(_, access)| access).or(spec.depth);
    Ok((access == Some(DepthAccess::ReadOnlySampled)).then_some(depth.resource))
}

/// Whether the frame's depth prepass writes the depth Opaque draws with, whether Opaque then
/// writes it or only tests it (a reused prepass depth with relief cards attaches it read-only).
/// When it does, a game pass after the prepass that writes depth completes the frame's depth,
/// and a later game pass can test it with [`DepthAccess::ReadOnly`]. When it does not (a frame
/// whose prepass keeps a depth of its own, or one with no prepass), what such a pass writes
/// reaches only the readers of the prepass, and the frame's depth needs its own writer.
pub fn prepass_writes_frame_depth(passes: &[PassDeclaration]) -> bool {
    let Some(prepass) = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::DepthNormalPrepass)
        .and_then(|pass| pass.depth.as_ref())
        .filter(|depth| !depth.read_only)
    else {
        return false;
    };
    OpaqueRouting::new(passes, None)
        .select()
        .ok()
        .and_then(|source| source.pass.depth.as_ref())
        .is_some_and(|depth| depth.resource == prepass.resource)
}

impl GameTargets {
    /// Adds to the binding table the subresources (one mip of one layer each, named with
    /// [`TargetDeclaration::mip`](super::TargetDeclaration::mip)) a preparation operation of the
    /// frame reads and writes, and marks the written ones prepared: the frame's preparation
    /// writes them before its first pass, so a pass of the frame may read them, and the frame
    /// counts them written when it is submitted. A view the table already holds for a written
    /// subresource is marked in place, so a pass that reads it, planned before or after, sees the
    /// same view.
    ///
    /// Call this from [`FrameFeature::plan`](worldrunner_render_post::FrameFeature::plan), then
    /// stage the operations that write the layers with
    /// [`PrepareContext::record_prepared`](worldrunner_render_post::PrepareContext::record_prepared)
    /// in the feature's `prepare`, each written layer exactly once.
    ///
    /// # Errors
    /// [`FrameError::AttachmentView`] for an undeclared target, layer or mip;
    /// [`FrameError::MissingProducer`] for a read of a subresource no submitted frame wrote;
    /// [`FrameError::AttachmentHazard`] for a subresource both read and written, and for a target
    /// that shares its name with another view of the frame;
    /// [`FrameError::RepeatedPreparedWrite`] for a subresource the frame's preparation already
    /// writes. Nothing is added on any refusal.
    pub fn plan_prepared(
        &self,
        reads: &[ResourceRef],
        writes: &[ResourceRef],
        views: &mut PlanningViews<'_>,
    ) -> Result<(), FrameError> {
        let mut added = Vec::new();
        for resource in reads {
            let view = self.view(*resource)?;
            if writes.contains(resource) {
                return Err(FrameError::AttachmentHazard(*resource));
            }
            if !view.retained() {
                return Err(FrameError::MissingProducer(*resource));
            }
            added.push(view);
        }
        let written = self.prepared_views(writes, views)?;
        views.extend_checked(added)?;
        for view in written {
            views.mark_prepared(view);
        }
        Ok(())
    }

    /// The views of `writes`, checked against each other and against the table.
    fn prepared_views(
        &self,
        writes: &[ResourceRef],
        views: &[AttachmentView],
    ) -> Result<Vec<AttachmentView>, FrameError> {
        let mut written = Vec::new();
        for (index, resource) in writes.iter().enumerate() {
            let view = self.view(*resource)?;
            match views.iter().find(|known| known.resource() == *resource) {
                Some(known) if known.texture() != view.texture() => {
                    return Err(FrameError::AttachmentHazard(*resource));
                }
                Some(known) if known.prepared_contents() => {
                    return Err(FrameError::RepeatedPreparedWrite(*resource));
                }
                _ if writes[..index].contains(resource) => {
                    return Err(FrameError::RepeatedPreparedWrite(*resource));
                }
                _ => written.push(view),
            }
        }
        Ok(written)
    }
}

fn feature_pass(pass: &PassDeclaration) -> Result<FeaturePass, FrameError> {
    let samples = pass
        .color
        .iter()
        .chain(&pass.additional_colors)
        .chain(&pass.depth)
        .map(|attachment| attachment.samples)
        .next()
        .ok_or(FrameError::AttachmentContract(pass.entry()))?;
    Ok(FeaturePass {
        slot: pass.slot,
        occurrence: pass.occurrence,
        reads: Vec::new(),
        color_format: pass.color.as_ref().map(|color| color.format),
        additional_color_formats: pass
            .additional_colors
            .iter()
            .map(|color| color.format)
            .collect(),
        depth_format: pass.depth.as_ref().map(|depth| depth.format),
        requires_no_depth: false,
        samples,
    })
}
