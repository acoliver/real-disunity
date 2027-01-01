//! Geometry declarations for the same linear executor as post stages.
use crate::FrameTargets;
use crate::plan_hash::{PlanMap, map_with_capacity, set_with_capacity};
use std::sync::{Arc, OnceLock};

mod compute;
mod drawn;
mod entries;
mod error;
mod finish;
mod frozen;
mod game;
pub mod graph;
#[cfg(test)]
mod graph_tests;
mod index;
#[cfg(test)]
mod index_tests;
mod planning_views;
#[cfg(test)]
mod prefix_participant_tests;
mod prepare;
mod prepared;
mod registered;
mod retained_copy;
pub use compute::ComputeDeclaration;
pub(crate) use compute::ComputeStaging;
pub use compute::StorageWrite;
pub use drawn::{DrawRecord, DrawRecords, assert_send_sync};
pub(crate) use entries::ProjectedEntries;
pub use entries::{AuthoredEntry, FrameEntries, ProgramImports, ProgramSegment};
pub use error::FrameError;
pub(crate) use frozen::LATE_ALPHA_REFLECTION;
pub(crate) use frozen::{opaque_depth_writers, scene_colors, validate_stock_order};
pub use game::{GameOrder, SampledRead};
pub use graph::{
    FrameState, GameFeatureId, GameNode, GamePassId, GraphError, GraphInput, GraphPass, StockNode,
    order,
};
pub(crate) use index::{EntryFeatures, Textures};
pub use planning_views::PlanningViews;
pub use prepare::PrepareContext;
use prepare::Staged;
pub use prepared::PreparedAccess;
pub use prepared::PreparedCommands;
pub use prepared::PreparedCompute;
pub use prepared::PreparedRefusal;
pub use prepared::PreparedWrite;
pub(crate) use registered::RegisteredFeature;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PassSlot {
    ShadowCasters(u32),
    DepthNormalPrepass,
    /// The engine G-buffer pass of a registered deferred route: after the prepass and the game's
    /// depth-prefix passes, before the pyramid and SSAO, so both read what it drew.
    DeferredGbuffer,
    DepthPyramid(u32),
    OcclusionMetadata(u32),
    Ssao,
    SsaoBlurHorizontal,
    SsaoBlur,
    Celestial,
    /// The engine lighting pass of a registered deferred route: after the game's passes before
    /// opaque, before Opaque, so forward materials still draw over the lit result.
    DeferredLighting,
    Opaque,
    /// Visible object IDs, tested against completed opaque depth without writing it.
    ContourIds,
    AfterOpaqueSnapshot,
    AfterOpaqueDepth,
    TransparentWater,
    /// Producers of the temporal mask that must follow the water pass's depth.
    TransparentWaterMask,
    /// Reflection receiver depth captured after water and before stock mesh blending.
    BeforeAlphaDepth,
    /// Stock reflection composition before mesh blending.
    ReflectionResolve,
    TransparentAlpha,
    AfterWaterDepth,
    ReflectionDepthPyramid(u32),
    ReflectionTrace,
    ReflectionMip(u32),
    ScreenSpaceAfterTransparent,
    /// A pass supplied by a game feature. Its position follows declared dependencies.
    Game(GamePassId),
    /// One checked operation contributed by a game program. Its position is authored explicitly.
    GameProgram,
}

impl PassSlot {
    /// Stage and layer of this role in stock forward composition, before conditional SSR ordering.
    pub const fn forward_position(self) -> Option<(u8, u32)> {
        match self {
            Self::ShadowCasters(layer) => Some((0, layer)),
            Self::DepthNormalPrepass => Some((1, 0)),
            Self::Game(_) => None,
            Self::DeferredGbuffer => Some((1, 2)),
            Self::DepthPyramid(level) => Some((2, level)),
            Self::OcclusionMetadata(level) => Some((3, level)),
            Self::Ssao => Some((4, 0)),
            Self::SsaoBlurHorizontal => Some((5, 0)),
            Self::SsaoBlur => Some((6, 0)),
            Self::Celestial => Some((7, 0)),
            Self::GameProgram => Some((8, 0)),
            Self::DeferredLighting => Some((8, 1)),
            Self::Opaque => Some((9, 0)),
            Self::ContourIds => Some((11, 0)),
            Self::AfterOpaqueSnapshot => Some((11, 1)),
            Self::AfterOpaqueDepth => Some((12, 0)),
            Self::TransparentWater => Some((13, 0)),
            Self::TransparentWaterMask => Some((14, 0)),
            Self::BeforeAlphaDepth => Some((14, 1)),
            Self::TransparentAlpha => Some((15, 0)),
            Self::AfterWaterDepth => Some((16, 0)),
            Self::ReflectionDepthPyramid(level) => Some((18, level)),
            Self::ReflectionTrace => Some((19, 0)),
            Self::ReflectionMip(level) => Some((20, level)),
            Self::ReflectionResolve | Self::ScreenSpaceAfterTransparent => Some((21, 0)),
        }
    }

    /// Role ordering used by the stock scene planner. The flag is for a planner-owned
    /// reflection entry scheduled before mesh alpha, not every occurrence of the role.
    pub const fn forward_order(self, pre_alpha_reflections: bool) -> Option<(u8, u32, u32)> {
        match (pre_alpha_reflections, self) {
            (true, Self::ReflectionDepthPyramid(level)) => Some((14, 2, level)),
            (true, Self::ReflectionTrace) => Some((14, 3, 0)),
            (true, Self::ReflectionMip(level)) => Some((14, 4, level)),
            (true, Self::ReflectionResolve) => Some((14, 5, 0)),
            _ => match self.forward_position() {
                Some((stage, layer)) => Some((stage, layer, 0)),
                None => None,
            },
        }
    }
}

/// Identity of one entry in an authored pass list: a role plus which appearance of
/// that role it is. A role may appear in a frame more than once, so a role alone does
/// not name an entry. `new(slot)` is the first appearance, which is what every
/// single-appearance declaration means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PassEntry {
    slot: PassSlot,
    occurrence: u32,
}
impl PassEntry {
    /// Reserved for the renderer’s stock mesh blend pass. Caller-authored alpha uses other occurrences.
    pub const STOCK_MESH_ALPHA: Self = Self::nth(PassSlot::TransparentAlpha, u32::MAX);

    pub const fn new(slot: PassSlot) -> Self {
        Self::nth(slot, 0)
    }
    pub const fn nth(slot: PassSlot, occurrence: u32) -> Self {
        Self { slot, occurrence }
    }
    pub const fn slot(self) -> PassSlot {
        self.slot
    }
    pub const fn occurrence(self) -> u32 {
        self.occurrence
    }
}
/// The role's name for the first appearance and `role#n` for the nth after it, so a
/// single-appearance entry reads exactly as its role always has. A game pass reads as
/// `Game(feature/pass)`, with its index when it has one.
impl std::fmt::Display for PassEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.slot {
            PassSlot::Game(id) => write!(formatter, "Game({id})")?,
            slot => write!(formatter, "{slot:?}")?,
        }
        match self.occurrence {
            0 => Ok(()),
            occurrence => write!(formatter, "#{occurrence}"),
        }
    }
}

/// A specific texture version and subresource, never an implicit latest value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceRef {
    pub name: &'static str,
    pub version: u32,
    pub mip: u32,
    pub layer: u32,
}
impl ResourceRef {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            version: 0,
            mip: 0,
            layer: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttachmentLoad {
    Load,
    ClearColor(wgpu::Color),
    ClearDepth(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentDeclaration {
    pub resource: ResourceRef,
    pub format: wgpu::TextureFormat,
    pub size: [u32; 2],
    pub samples: u32,
    pub load: AttachmentLoad,
    pub store: wgpu::StoreOp,
    /// Attach a depth target without writing it, so the same pass may also sample it.
    /// Requires `load: Load` and `store: Store`.
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PassDeclaration {
    /// The role: timing label, capture label and the `DrawContext` a feature sees.
    pub slot: PassSlot,
    /// Which appearance of `slot` this is; `slot` and `occurrence` together are the entry.
    pub occurrence: u32,
    pub color: Option<AttachmentDeclaration>,
    /// Additional indexed color outputs after location zero.
    pub additional_colors: Vec<AttachmentDeclaration>,
    pub depth: Option<AttachmentDeclaration>,
    /// Present for a compute pass: an entry with no attachments where the frame records, in one
    /// compute pass, the work its features stage for it with
    /// [`PrepareContext::record_in_compute_pass`], and which writes the subresources the
    /// declaration names through storage images.
    pub compute: Option<ComputeDeclaration>,
    /// Ordering and declared reads for a game pass; stock entries have no game declaration.
    pub game: Option<GameOrder>,
}
impl PassDeclaration {
    pub const fn new(slot: PassSlot) -> Self {
        Self::nth(slot, 0)
    }
    pub const fn nth(slot: PassSlot, occurrence: u32) -> Self {
        let game = match slot {
            PassSlot::Game(_) => Some(GameOrder {
                prefix: false,
                over_stock_gbuffer: false,
                state: None,
                over: Vec::new(),
                reads: Vec::new(),
            }),
            _ => None,
        };
        Self {
            slot,
            occurrence,
            color: None,
            additional_colors: Vec::new(),
            depth: None,
            compute: None,
            game,
        }
    }
    pub const fn entry(&self) -> PassEntry {
        PassEntry::nth(self.slot, self.occurrence)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeaturePass {
    /// The role of the entry this feature draws in.
    pub slot: PassSlot,
    /// Which appearance of `slot` it draws in; `slot` and `occurrence` together name the entry.
    pub occurrence: u32,
    pub reads: Vec<ResourceRef>,
    pub color_format: Option<wgpu::TextureFormat>,
    pub additional_color_formats: Vec<wgpu::TextureFormat>,
    pub depth_format: Option<wgpu::TextureFormat>,
    /// This pipeline can only draw in an entry without a depth attachment.
    pub requires_no_depth: bool,
    pub samples: u32,
}
impl FeaturePass {
    pub const fn new(slot: PassSlot) -> Self {
        Self::nth(slot, 0)
    }
    pub const fn nth(slot: PassSlot, occurrence: u32) -> Self {
        Self {
            slot,
            occurrence,
            reads: Vec::new(),
            color_format: None,
            additional_color_formats: Vec::new(),
            depth_format: None,
            requires_no_depth: false,
            samples: 1,
        }
    }
    pub const fn entry(&self) -> PassEntry {
        PassEntry::nth(self.slot, self.occurrence)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FeatureDeclaration {
    pub passes: Vec<FeaturePass>,
    pub effects: Vec<&'static str>,
}
impl FeatureDeclaration {
    pub fn new(slot: PassSlot) -> Self {
        Self {
            passes: vec![FeaturePass::new(slot)],
            effects: Vec::new(),
        }
    }
}

/// Validates the authored sequence without allocating, preparing or encoding anything.
pub fn validate_frame(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
    requested: &[&'static str],
) -> Result<(), FrameError> {
    validate_products(passes, features, requested, &[], &[])
}

/// The checks `encode_geometry` makes before anything is prepared, in its order.
pub(crate) fn validate_plan(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
    requested: &[&'static str],
    views: &[AttachmentView],
) -> Result<(), FrameError> {
    validate_products(passes, features, requested, views, &[])?;
    validate_views(passes, views)
}

#[cfg(test)]
pub(crate) fn validate_frame_inputs(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
    requested: &[&'static str],
    views: &[AttachmentView],
) -> Result<(), FrameError> {
    validate_products(passes, features, requested, views, &[])
}

pub(crate) fn validate_products(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
    requested: &[&'static str],
    views: &[AttachmentView],
    native_outputs: &[(usize, ResourceRef, Product)],
) -> Result<(), FrameError> {
    validate_transparency(features)?;
    let entries = index::EntryFeatures::new(passes, features);
    if let Some(entry) = entries.repeated() {
        return Err(FrameError::DuplicatePass(entry));
    }
    validate_requested_effects(requested, features)?;
    if let Some(entry) = entries.unauthored() {
        return Err(FrameError::MissingPass(entry));
    }
    let mut produced = initial_products(views);
    let mut attachments = Vec::new();
    let mut native_outputs = native_outputs.iter().peekable();
    for (index, pass) in passes.iter().enumerate() {
        while let Some(&(_, resource, product)) = native_outputs.next_if(|(at, _, _)| *at == index)
        {
            produced.insert(resource, product);
        }
        if let Some(compute) = &pass.compute {
            compute::validate_compute_pass(pass, compute, entries.of_pass(index), &mut produced)?;
            continue;
        }
        validate_raster_products(
            pass,
            entries.of_pass(index),
            &mut attachments,
            &mut produced,
        )?;
    }
    Ok(())
}

fn validate_requested_effects(
    requested: &[&'static str],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    for effect in requested {
        if !features
            .iter()
            .any(|feature| feature.effects.contains(effect))
        {
            return Err(FrameError::UnsupportedEffect(effect));
        }
    }
    Ok(())
}

fn initial_products(views: &[AttachmentView]) -> Produced {
    let mut produced: Produced = map_with_capacity(views.len());
    produced.extend(
        views
            .iter()
            .filter(|view| view.retained || view.prepared)
            .map(|view| {
                (
                    view.resource(),
                    Product {
                        format: view.format(),
                        size: view.size(),
                        samples: view.texture().sample_count(),
                        store: wgpu::StoreOp::Store,
                    },
                )
            }),
    );
    produced
}

fn validate_raster_products<'a>(
    pass: &'a PassDeclaration,
    features: impl Iterator<Item = &'a FeaturePass>,
    attachments: &mut Vec<&'a AttachmentDeclaration>,
    produced: &mut Produced,
) -> Result<(), FrameError> {
    attachments.clear();
    attachments.extend(
        pass.color
            .iter()
            .chain(&pass.additional_colors)
            .chain(&pass.depth),
    );
    validate_attachments(pass, attachments, produced)?;
    for feature in features {
        validate_feature(pass, feature, attachments, produced)?;
    }
    for attachment in attachments.iter() {
        produced.insert(attachment.resource, Product::of(attachment));
    }
    Ok(())
}

/// What the earlier passes of a frame left of each resource, for the passes that read or load it.
type Produced = PlanMap<ResourceRef, Product>;

/// The shape and storage a pass left a resource with.
#[derive(Clone, Copy)]
pub(crate) struct Product {
    format: wgpu::TextureFormat,
    size: [u32; 2],
    samples: u32,
    store: wgpu::StoreOp,
}
impl Product {
    pub(crate) fn of_view(view: &AttachmentView, stored: bool) -> Self {
        Self {
            format: view.format(),
            size: view.size(),
            samples: view.texture().sample_count(),
            store: if stored {
                wgpu::StoreOp::Store
            } else {
                wgpu::StoreOp::Discard
            },
        }
    }

    const fn of(attachment: &AttachmentDeclaration) -> Self {
        Self {
            format: attachment.format,
            size: attachment.size,
            samples: attachment.samples,
            store: attachment.store,
        }
    }
}
/// Each transparent entry may hold one transparent feature. Entries run in the order the frame
/// lists them, so water and alpha in separate entries compose in that order; several features in
/// one entry would need their packets sorted against each other, which the executor does not do.
fn validate_transparency(features: &[FeatureDeclaration]) -> Result<(), FrameError> {
    let mut seen = std::collections::BTreeSet::new();
    features
        .iter()
        .flat_map(|feature| &feature.passes)
        .filter(|pass| {
            matches!(
                pass.slot,
                PassSlot::TransparentWater | PassSlot::TransparentAlpha
            )
        })
        .find(|pass| !seen.insert(pass.entry()))
        .map_or(Ok(()), |pass| {
            Err(FrameError::TransparentOrdering(pass.entry()))
        })
}
/// Structural sample-count check, for callers that cannot ask the adapter.
///
/// 2x and 8x are admitted only when `extended` says the device enabled adapter-specific
/// format features, and then for formats that can be multisampled at all. Whether the
/// adapter supports the exact count is checked by `FrameConfig::validate_adapter`
/// before a frame is built.
pub(crate) fn sample_count_admissible(
    format: wgpu::TextureFormat,
    samples: u32,
    extended: bool,
) -> bool {
    let probe = match samples {
        1 => 1,
        4 => 4,
        2 | 8 if extended => 4,
        _ => return false,
    };
    format
        .guaranteed_format_features(wgpu::Features::empty())
        .flags
        .sample_count_supported(probe)
}
fn validate_attachments(
    pass: &PassDeclaration,
    attachments: &[&AttachmentDeclaration],
    produced: &Produced,
) -> Result<(), FrameError> {
    if attachments.is_empty() {
        return Err(FrameError::AttachmentContract(pass.entry()));
    }
    validate_attachment_shapes(pass, attachments)?;
    for attachment in attachments {
        let depth = pass
            .depth
            .as_ref()
            .is_some_and(|item| std::ptr::eq(item, *attachment));
        if attachment.size.contains(&0)
            || !sample_count_admissible(attachment.format, attachment.samples, true)
            || attachment.format.is_depth_stencil_format() != depth
            || (depth && !attachment.format.has_depth_aspect())
            || !attachment
                .format
                .guaranteed_format_features(wgpu::Features::empty())
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            || matches!(attachment.load, AttachmentLoad::ClearDepth(value) if !value.is_finite() || !(0.0..=1.0).contains(&value))
            || matches!(
                (depth, attachment.load),
                (true, AttachmentLoad::ClearColor(_)) | (false, AttachmentLoad::ClearDepth(_))
            )
        {
            return Err(FrameError::AttachmentContract(pass.entry()));
        }
        validate_attachment_producer(pass, attachment, produced)?;
    }
    Ok(())
}

fn validate_attachment_producer(
    pass: &PassDeclaration,
    attachment: &AttachmentDeclaration,
    produced: &Produced,
) -> Result<(), FrameError> {
    if produced.contains_key(&attachment.resource)
        && WRITTEN_ONCE.contains(&attachment.resource.name)
    {
        return Err(FrameError::AttachmentHazard(attachment.resource));
    }
    if attachment.load == AttachmentLoad::Load {
        let previous = require_producer(produced, attachment.resource)?;
        if previous.format != attachment.format
            || previous.size != attachment.size
            || previous.samples != attachment.samples
        {
            return Err(FrameError::AttachmentContract(pass.entry()));
        }
    } else if produced.contains_key(&attachment.resource) {
        return Err(FrameError::AttachmentHazard(attachment.resource));
    }
    Ok(())
}
/// Stock products a frame writes once: no pass may write them again after their writer.
const WRITTEN_ONCE: [&str; 4] = [
    "opaque snapshot color",
    "opaque snapshot depth",
    "opaque snapshot device depth",
    "post-water depth",
];

fn validate_attachment_shapes(
    pass: &PassDeclaration,
    attachments: &[&AttachmentDeclaration],
) -> Result<(), FrameError> {
    for (index, attachment) in attachments.iter().enumerate() {
        if attachments[..index]
            .iter()
            .any(|other| other.resource == attachment.resource)
        {
            return Err(FrameError::AttachmentHazard(attachment.resource));
        }
        if attachment.size != attachments[0].size || attachment.samples != attachments[0].samples {
            return Err(FrameError::AttachmentContract(pass.entry()));
        }
    }
    Ok(())
}

fn validate_feature(
    pass: &PassDeclaration,
    feature: &FeaturePass,
    attachments: &[&AttachmentDeclaration],
    produced: &Produced,
) -> Result<(), FrameError> {
    if attachments
        .iter()
        .any(|attachment| attachment.samples != feature.samples)
        || feature
            .color_format
            .is_some_and(|format| pass.color.as_ref().is_none_or(|a| a.format != format))
        || feature.additional_color_formats.iter().ne(pass
            .additional_colors
            .iter()
            .map(|attachment| &attachment.format))
        || (feature.requires_no_depth && pass.depth.is_some())
        || feature
            .depth_format
            .is_some_and(|format| pass.depth.as_ref().is_none_or(|a| a.format != format))
    {
        return Err(FrameError::AttachmentContract(pass.entry()));
    }
    for resource in &feature.reads {
        let sampled_depth = pass.depth.as_ref().is_some_and(|depth| {
            depth.resource == *resource && depth.read_only && depth.load == AttachmentLoad::Load
        });
        if !sampled_depth && attachments.iter().any(|a| a.resource == *resource) {
            return Err(FrameError::AttachmentHazard(*resource));
        }
        require_producer(produced, *resource)?;
    }
    Ok(())
}

fn require_producer(produced: &Produced, resource: ResourceRef) -> Result<&Product, FrameError> {
    match produced.get(&resource) {
        None => Err(FrameError::MissingProducer(resource)),
        Some(previous) if previous.store == wgpu::StoreOp::Discard => {
            Err(FrameError::LoadAfterDiscard(resource))
        }
        Some(previous) => Ok(previous),
    }
}

pub struct BuildContext<'a> {
    pub device: &'a wgpu::Device,
    pub targets: &'a FrameTargets,
}
/// Later geometry slices will add view identifiers/bindings and validated
/// inter-slot compute, copy and fullscreen operations. Those operations are not
/// part of this geometry-only interface; stock effect validation remains separate.
pub struct DrawContext {
    /// The role of the entry being drawn, which is `entry.slot()`.
    pub slot: PassSlot,
    /// The entry being drawn. A feature declared in two entries of one role tells them
    /// apart by `entry.occurrence()`.
    pub entry: PassEntry,
}
impl DrawContext {
    pub const fn new(entry: PassEntry) -> Self {
        Self {
            slot: entry.slot(),
            entry,
        }
    }
}

/// Features receive neither a queue nor authority to open or replace attachments.
pub trait FrameFeature {
    fn declare(&self) -> FeatureDeclaration;
    /// Adds owned attachments/passes before validation, never uploads or encodes.
    fn plan(
        &self,
        _passes: &mut Vec<PassDeclaration>,
        _views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        Ok(self.declare())
    }
    fn build(&self, context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError>;
}
/// Preparation may stage uploads, but must not publish resident state.
/// Stage publication in `commit`, after every preparation succeeds. The enclosing
/// frame publishes those edits only after submission.
///
/// A prepared feature is shared with whichever thread records its passes, so it and everything
/// its draws read are `Send + Sync`. A draw only records: what it counted it returns, and the
/// feature stages that in `finish_draws` on the recording thread.
pub trait PreparedFeature: Send + Sync {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError>;
    fn commit(&mut self, _context: &mut PrepareContext<'_>) {}
    /// Stages completed draw results after the scheduler's checked encoder closes its passes.
    /// `drawn` holds what this feature's draws returned in this frame, in plan order.
    fn finish_draws(&mut self, _context: &mut PrepareContext<'_>, _drawn: DrawRecords) {}
    /// Records the feature's commands for `context.entry` into `pass` and returns what it
    /// counted. A draw publishes and stages nothing.
    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord;
    #[cfg(feature = "test-support")]
    fn draw_stock(
        &self,
        context: &DrawContext,
        draw: crate::contracts::StockDraw<'_, '_, '_>,
    ) -> DrawRecord {
        draw.draw_unobserved(self, context)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeatureId(pub(crate) usize);

/// Borrowed features use the same prepare/draw boundary as retained registrations.
/// This lets a resident scene keep its existing exclusive handle-editing API.
pub struct BorrowedFeature<'a> {
    pub declaration: FeatureDeclaration,
    pub prepared: &'a mut dyn PreparedFeature,
}

/// Views are borrowed for this encode only; plans never retain surface views.
#[derive(Clone, Debug)]
pub struct AttachmentView {
    retained: bool,
    initialized_allocation: bool,
    /// Written by a staged preparation operation before the frame's first pass.
    prepared: bool,
    resource: ResourceRef,
    view: wgpu::TextureView,
    /// The depth-only view of a combined depth/stencil format, made when a pass first samples it
    /// and shared by every copy of this view.
    sampled: Arc<OnceLock<wgpu::TextureView>>,
    format: wgpu::TextureFormat,
}
impl AttachmentView {
    /// Declares initialized contents from an earlier ordered submission. The caller
    /// must retain the allocation and submit encoders in preparation order.
    #[must_use]
    pub fn with_retained_contents(mut self) -> Self {
        self.retained = true;
        self
    }
    /// Whether this view declares initialized contents from an earlier ordered submission.
    pub fn retained(&self) -> bool {
        self.retained
    }

    /// Declares that the allocation behind this view holds initialized contents from an earlier
    /// ordered submission in other layers, without claiming any for this view's own layer. Every
    /// view of a texture whose allocation is initialized is declared the same way, so the frame
    /// imports the texture once whichever of its layers the frame attaches. The caller must
    /// retain the allocation and submit encoders in preparation order.
    #[must_use]
    pub fn with_initialized_allocation(mut self) -> Self {
        self.initialized_allocation = true;
        self
    }

    /// Whether the allocation behind this view holds initialized contents from an earlier
    /// ordered submission: this view's own, or another layer's.
    pub fn allocation_initialized(&self) -> bool {
        self.retained || self.initialized_allocation
    }

    pub const fn resource(&self) -> ResourceRef {
        self.resource
    }
    pub fn texture(&self) -> &wgpu::Texture {
        self.view.texture()
    }
    /// The exact checked attachment view, including both aspects of combined depth/stencil.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
    /// A sampled view of the checked mip and layer, selecting only depth for combined formats.
    pub fn sampled_view(&self) -> wgpu::TextureView {
        if !self.format.has_stencil_aspect() || !self.format.has_depth_aspect() {
            return self.view.clone();
        }
        self.sampled
            .get_or_init(|| {
                self.texture().create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    aspect: wgpu::TextureAspect::DepthOnly,
                    base_mip_level: self.resource.mip,
                    mip_level_count: Some(1),
                    base_array_layer: self.resource.layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .clone()
    }
    /// The checked view's attachment format, not an inferred pipeline format.
    pub const fn format(&self) -> wgpu::TextureFormat {
        self.format
    }
    /// The selected mip's extent, independent of the parent texture's base size.
    pub fn size(&self) -> [u32; 2] {
        [
            (self.texture().width() >> self.resource.mip).max(1),
            (self.texture().height() >> self.resource.mip).max(1),
        ]
    }
    /// Whether `other` binds what this view binds: the same subresource of the same texture,
    /// under the same resource and format, with the same declared contents. That is everything
    /// the frame's checks and its compile read of a view.
    pub(crate) fn binds_like(&self, other: &Self) -> bool {
        self.resource == other.resource
            && self.format == other.format
            && self.retained == other.retained
            && self.initialized_allocation == other.initialized_allocation
            && self.prepared == other.prepared
            && self.texture() == other.texture()
    }
    /// Relabels a checked view without changing its selected mip or layer.
    pub fn with_resource(&self, resource: ResourceRef) -> Result<Self, FrameError> {
        if self.resource.mip != resource.mip || self.resource.layer != resource.layer {
            return Err(FrameError::AttachmentView(self.resource));
        }
        Ok(Self {
            resource,
            retained: self.retained,
            initialized_allocation: self.initialized_allocation,
            prepared: self.prepared,
            view: self.view.clone(),
            sampled: self.sampled.clone(),
            format: self.format,
        })
    }
    /// Creates the exact declared single-mip, single-layer view, avoiding caller/view drift.
    pub fn new(resource: ResourceRef, texture: &wgpu::Texture) -> Result<Self, FrameError> {
        if texture.dimension() != wgpu::TextureDimension::D2
            || resource.mip >= texture.mip_level_count()
            || resource.layer >= texture.depth_or_array_layers()
        {
            return Err(FrameError::AttachmentView(resource));
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(texture.format()),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_mip_level: resource.mip,
            mip_level_count: Some(1),
            base_array_layer: resource.layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        Ok(Self {
            resource,
            view,
            retained: false,
            initialized_allocation: false,
            prepared: false,
            sampled: Arc::default(),
            format: texture.format(),
        })
    }
}

pub(crate) fn validate_views(
    passes: &[PassDeclaration],
    views: &[AttachmentView],
) -> Result<(), FrameError> {
    let by_resource = unique_views(views)?;
    for attachment in passes.iter().flat_map(|pass| {
        pass.color
            .iter()
            .chain(&pass.additional_colors)
            .chain(&pass.depth)
    }) {
        let view = by_resource
            .get(&attachment.resource)
            .ok_or(FrameError::AttachmentView(attachment.resource))?;
        let texture = view.view.texture();
        if view.format() != attachment.format
            || texture.sample_count() != attachment.samples
            || view.size() != attachment.size
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(FrameError::AttachmentView(attachment.resource));
        }
    }
    compute::validate_storage_views(passes, &by_resource)
}

/// The views by resource. The first view that repeats the resource, or the mip and layer of the
/// texture, of an earlier one is refused as a hazard.
fn unique_views(
    views: &[AttachmentView],
) -> Result<PlanMap<ResourceRef, &AttachmentView>, FrameError> {
    let mut by_resource = map_with_capacity(views.len());
    let mut subresources = set_with_capacity(views.len());
    let mut textures = Textures::default();
    for view in views {
        let first_of_subresource = subresources.insert((
            textures.number(view.view.texture()),
            view.resource.mip,
            view.resource.layer,
        ));
        if !first_of_subresource || by_resource.insert(view.resource, view).is_some() {
            return Err(FrameError::AttachmentHazard(view.resource));
        }
    }
    Ok(by_resource)
}

/// Complete borrowed geometry contract, validated before feature preparation.
pub struct FramePlan<'a> {
    pub entries: FrameEntries<'a>,
    pub views: &'a [AttachmentView],
    pub requested: &'a [&'static str],
}
