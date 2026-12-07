use super::snapshots::{
    BEFORE_ALPHA_DEPTH, COLOR, DEVICE_DEPTH, LINEAR_DEPTH, POST_WATER_DEPTH,
    POST_WATER_DEVICE_DEPTH, SnapshotFeature, Snapshots,
};
use crate::compositor::pass_plan::{PassPlan, PassPlanMut};
use crate::frame::FrameUniform;
use worldrunner_render_gpu::configuration::{
    AllocationReservation, AllocationSet, ConfigurationError,
};
use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, FrameConfig, FrameError, PassDeclaration, PassEntry,
    PassSlot, ResourceRef,
};

/// The frame a snapshot executor is built for.
#[derive(Clone, Copy)]
pub(crate) struct SnapshotFrame<'a> {
    pub config: FrameConfig,
    pub uniform: &'a FrameUniform,
    /// The frame slot, which selects the snapshot bank the executor reads and writes.
    pub slot: usize,
    pub before_alpha: &'a BeforeAlphaDepth,
}

/// The Opaque pass's views the snapshots are taken from. A view is present when the request
/// snapshots it.
#[derive(Clone, Copy)]
struct SnapshotSources<'a> {
    color: Option<&'a AttachmentView>,
    depth: Option<&'a AttachmentView>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotRequest {
    pub color: bool,
    pub depth: bool,
    pub final_depth: bool,
    pub before_alpha: bool,
    /// The device depth copies, which only a game reads.
    pub device: DeviceCopies,
}

/// The device depth copies a frame writes beside its linear depths. Each is written by the pass
/// of its linear depth, so requesting one requests that pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeviceCopies {
    /// The opaque depth's own values.
    pub opaque: bool,
    /// The post-water depth's own values.
    pub post_water: bool,
}

pub(crate) fn opaque_source<'a>(
    passes: &[PassDeclaration],
    views: &'a [AttachmentView],
    config: FrameConfig,
    depth: bool,
) -> Result<&'a AttachmentView, FrameError> {
    let opaque = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Opaque)
        .ok_or(FrameError::MissingPass(PassEntry::new(PassSlot::Opaque)))?;
    let attachment = if depth { &opaque.depth } else { &opaque.color }
        .as_ref()
        .ok_or(FrameError::AttachmentContract(PassEntry::new(
            PassSlot::Opaque,
        )))?;
    let view = views
        .iter()
        .find(|view| view.resource() == attachment.resource)
        .ok_or(FrameError::AttachmentView(attachment.resource))?;
    let format = if depth && attachment.format == wgpu::TextureFormat::Depth32FloatStencil8 {
        attachment.format
    } else if depth {
        wgpu::TextureFormat::Depth32Float
    } else {
        config.format
    };
    if attachment.size != config.size
        || attachment.samples != config.samples
        || attachment.format != format
        || view.size() != config.size
        || view.texture().sample_count() != config.samples
        || view.format() != format
        || !view
            .texture()
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(FrameError::AttachmentContract(PassEntry::new(
            PassSlot::Opaque,
        )));
    }
    Ok(view)
}

impl SnapshotRequest {
    pub(crate) const fn any(self) -> bool {
        self.color
            || self.depth
            || self.final_depth
            || self.before_alpha
            || self.device.opaque
            || self.device.post_water
    }
}

/// The snapshots the declared reads ask for. Water the stock passes draw always asks for the
/// final depth; a read of it, or of its device depth, asks for it whether or not they do.
pub(crate) fn snapshot_request(reads: &[ResourceRef], water: bool) -> SnapshotRequest {
    let reads_named = |name: &str| reads.iter().any(|read| read.name == name);
    let device = DeviceCopies {
        opaque: reads_named(DEVICE_DEPTH),
        post_water: reads_named(POST_WATER_DEVICE_DEPTH),
    };
    SnapshotRequest {
        color: reads_named(COLOR),
        depth: reads_named(LINEAR_DEPTH) || device.opaque,
        final_depth: water
            || reads_named(POST_WATER_DEPTH)
            || device.post_water
            || reads_named(BEFORE_ALPHA_DEPTH),
        before_alpha: reads_named(BEFORE_ALPHA_DEPTH),
        device,
    }
}

/// The Opaque pass's colour and depth views, as far as `request` snapshots them.
fn sources(
    plan: PassPlan<'_>,
    config: FrameConfig,
    request: SnapshotRequest,
) -> Result<(Option<AttachmentView>, Option<AttachmentView>), FrameError> {
    if request.color && config.format != wgpu::TextureFormat::Rgba16Float {
        return Err(FrameError::UnsupportedEffect("snapshots require HDR"));
    }
    let PassPlan { passes, views } = plan;
    let color = request
        .color
        .then(|| opaque_source(passes, views, config, false).cloned())
        .transpose()?;
    let depth = (request.depth || request.final_depth || request.before_alpha)
        .then(|| opaque_source(passes, views, config, true).cloned())
        .transpose()?;
    Ok((color, depth))
}

pub(crate) enum BeforeAlphaDepth {
    Unbudgeted,
    Budgeted(Option<AllocationReservation>),
}

pub(crate) fn before_alpha_allocations(config: FrameConfig) -> AllocationSet {
    let [w, h] = config.size;
    let mut allocations = AllocationSet::default();
    allocations.texture(
        "reflection depth before mesh alpha",
        [w, h, 1],
        wgpu::TextureFormat::R32Float,
        [1, 1],
        3,
    );
    allocations
}

pub(crate) fn ensure_before_alpha_depth(
    device: &wgpu::Device,
    config: FrameConfig,
    snapshot: &mut Snapshots,
    admission: &BeforeAlphaDepth,
) -> Result<(), FrameError> {
    if matches!(admission, BeforeAlphaDepth::Budgeted(None)) {
        let required = before_alpha_allocations(config)
            .validate(&device.limits())
            .map_err(ConfigurationError::Invalid)?;
        // The allowance for this allocation is zero until its owner reserves it.
        return Err(ConfigurationError::Budget {
            required,
            budget: 0,
        }
        .into());
    }
    snapshot.before_alpha.get_or_insert_with(|| {
        crate::ssao::passes::texture(device, config.size, wgpu::TextureFormat::R32Float)
    });
    Ok(())
}

/// The executor of the frame slot's snapshots, which allocates the banks on first use.
fn executor(
    device: &wgpu::Device,
    slots: &mut Option<[Snapshots; 3]>,
    input: SnapshotFrame<'_>,
    sources: SnapshotSources<'_>,
    request: SnapshotRequest,
) -> Result<SnapshotFeature, FrameError> {
    let SnapshotFrame {
        config,
        uniform,
        slot,
        before_alpha,
    } = input;
    let snapshots =
        slots.get_or_insert_with(|| std::array::from_fn(|_| Snapshots::new(device, config)));
    if request.device.opaque || request.device.post_water {
        snapshots[slot] = snapshots[slot].with_device_depths(
            device,
            request.device.opaque,
            request.device.post_water,
        );
    }
    let snapshot = &mut snapshots[slot];
    if request.before_alpha {
        ensure_before_alpha_depth(device, config, snapshot, before_alpha)?;
    }
    Ok(SnapshotFeature {
        snapshots: snapshot.clone(),
        frame: *uniform,
        color_source: sources
            .color
            .map(|view| snapshot.source_group(device, view, false)),
        depth_source: sources
            .depth
            .map(|view| snapshot.source_group(device, view, true)),
        device_depth: request.device.opaque,
        final_device_depth: request.device.post_water,
    })
}

/// The executor of the snapshots a planned frame requested, from its planned passes and views.
///
/// # Errors
/// When the Opaque pass cannot be snapshotted as the request asks.
pub(crate) fn snapshot_executor(
    device: &wgpu::Device,
    slots: &mut Option<[Snapshots; 3]>,
    input: SnapshotFrame<'_>,
    plan: PassPlan<'_>,
    request: SnapshotRequest,
) -> Result<Option<SnapshotFeature>, FrameError> {
    if !request.any() {
        return Ok(None);
    }
    let (color, depth) = sources(plan, input.config, request)?;
    Ok(Some(executor(
        device,
        slots,
        input,
        SnapshotSources {
            color: color.as_ref(),
            depth: depth.as_ref(),
        },
        request,
    )?))
}

/// The feature that draws the snapshots a frame asks for: its declaration and its executor.
pub(crate) struct SnapshotDrawing {
    pub declaration: FeatureDeclaration,
    pub feature: SnapshotFeature,
}

/// What the snapshots the declared reads ask for come to: the request, and the feature that
/// draws them when the request asks for any.
pub(crate) struct SnapshotPlan {
    pub request: SnapshotRequest,
    pub drawing: Option<SnapshotDrawing>,
}

/// Plans the snapshots the declared `reads` ask for: their passes and views, the declaration of
/// the feature that draws them and its executor.
///
/// # Errors
/// When the Opaque pass cannot be snapshotted as the request asks.
pub(crate) fn snapshot_feature(
    device: &wgpu::Device,
    slots: &mut Option<[Snapshots; 3]>,
    input: SnapshotFrame<'_>,
    plan: PassPlanMut<'_>,
    reads: &[ResourceRef],
    water: bool,
) -> Result<SnapshotPlan, FrameError> {
    let request = snapshot_request(reads, water);
    if !request.any() {
        return Ok(SnapshotPlan {
            request,
            drawing: None,
        });
    }
    let PassPlanMut { passes, views } = plan;
    let (color, depth) = sources(PassPlan { passes, views }, input.config, request)?;
    let feature = executor(
        device,
        slots,
        input,
        SnapshotSources {
            color: color.as_ref(),
            depth: depth.as_ref(),
        },
        request,
    )?;
    let declaration =
        feature
            .snapshots
            .schedule(passes, views, request, color.as_ref(), depth.as_ref())?;
    Ok(SnapshotPlan {
        request,
        drawing: Some(SnapshotDrawing {
            declaration,
            feature,
        }),
    })
}
