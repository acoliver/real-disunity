use super::snapshots::{
    COLOR, DEVICE_DEPTH, LINEAR_DEPTH, POST_WATER_DEPTH, POST_WATER_DEVICE_DEPTH, SnapshotFeature,
    Snapshots,
};
use crate::compositor::pass_plan::{OpaqueRouting, PassPlanMut};
use crate::frame::FrameUniform;
use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, FrameConfig, FrameError, PassDeclaration, ResourceRef,
};

/// The frame a snapshot executor is built for.
#[derive(Clone, Copy)]
pub(crate) struct SnapshotFrame<'a> {
    pub config: FrameConfig,
    pub uniform: &'a FrameUniform,
    /// The frame slot, which selects the snapshot bank the executor reads and writes.
    pub slot: usize,
}

/// The scene views the snapshots are taken from. A view is present when the request
/// snapshots it.
#[derive(Clone, Copy)]
struct SnapshotSources<'a> {
    color: Option<&'a AttachmentView>,
    depth: Option<&'a AttachmentView>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotRequest {
    pub color: bool,
    pub depths: DepthWrites,
    pub device: DeviceCopies,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DepthWrites {
    pub linear: bool,
    pub post_water: bool,
    pub before_alpha: bool,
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

pub(crate) fn snapshot_source<'a>(
    source: &PassDeclaration,
    views: &'a [AttachmentView],
    config: FrameConfig,
    depth: bool,
) -> Result<&'a AttachmentView, FrameError> {
    let entry = source.entry();
    let attachment = if depth { &source.depth } else { &source.color }
        .as_ref()
        .ok_or(FrameError::AttachmentContract(entry))?;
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
        return Err(FrameError::AttachmentContract(entry));
    }
    Ok(view)
}

impl SnapshotRequest {
    pub(crate) const fn any(self) -> bool {
        self.color
            || self.depths.linear
            || self.depths.post_water
            || self.depths.before_alpha
            || self.device.opaque
            || self.device.post_water
    }

    pub(crate) const fn union(self, other: Self) -> Self {
        Self {
            color: self.color || other.color,
            depths: DepthWrites {
                linear: self.depths.linear || other.depths.linear,
                post_water: self.depths.post_water || other.depths.post_water,
                before_alpha: self.depths.before_alpha || other.depths.before_alpha,
            },
            device: DeviceCopies {
                opaque: self.device.opaque || other.device.opaque,
                post_water: self.device.post_water || other.device.post_water,
            },
        }
    }

    pub(crate) fn ensure_depths(
        self,
        snapshot: &mut Snapshots,
        device: &wgpu::Device,
        config: FrameConfig,
    ) {
        *snapshot = snapshot.with_device_depths(device, self.device.opaque, self.device.post_water);
        snapshot.ensure_depths(device, config, self.depths.linear, self.depths.post_water);
        if self.depths.before_alpha {
            snapshot.ensure_before_alpha_depth(device, config);
        }
    }
}

/// The snapshots the declared reads ask for. Water the stock passes draw always asks for the
/// final depth; a read of it, or of its device depth, asks for it whether or not they do.
pub(crate) fn snapshot_request(reads: &[ResourceRef]) -> SnapshotRequest {
    let reads_named = |name: &str| reads.iter().any(|read| read.name == name);
    let device = DeviceCopies {
        opaque: reads_named(DEVICE_DEPTH),
        post_water: reads_named(POST_WATER_DEVICE_DEPTH),
    };
    SnapshotRequest {
        color: reads_named(COLOR),
        depths: DepthWrites {
            linear: reads_named(LINEAR_DEPTH) || device.opaque,
            post_water: reads_named(POST_WATER_DEPTH) || device.post_water,
            before_alpha: false,
        },
        device,
    }
}

/// The stock water and reflection passes read colour and both linear depths.
pub(crate) fn stock_snapshot_request(
    ssr: bool,
    water: bool,
    before_alpha: bool,
) -> SnapshotRequest {
    let stock = ssr || water;
    SnapshotRequest {
        color: stock,
        depths: DepthWrites {
            linear: stock,
            post_water: stock,
            before_alpha: ssr && before_alpha,
        },
        device: DeviceCopies::default(),
    }
}

/// The colour and depth views requested by the snapshot plan.
fn sources(
    source: &PassDeclaration,
    views: &[AttachmentView],
    config: FrameConfig,
    request: SnapshotRequest,
) -> Result<(Option<AttachmentView>, Option<AttachmentView>), FrameError> {
    if request.color && config.format != wgpu::TextureFormat::Rgba16Float {
        return Err(FrameError::UnsupportedEffect("snapshots require HDR"));
    }
    let color = request
        .color
        .then(|| snapshot_source(source, views, config, false).cloned())
        .transpose()?;
    let depth = (request.depths.linear || request.depths.post_water || request.depths.before_alpha)
        .then(|| snapshot_source(source, views, config, true).cloned())
        .transpose()?;
    Ok((color, depth))
}

/// The executor of the frame slot's snapshots, which allocates the banks on first use.
fn executor(
    device: &wgpu::Device,
    slots: &mut Option<[Snapshots; 3]>,
    input: SnapshotFrame<'_>,
    sources: SnapshotSources<'_>,
    request: SnapshotRequest,
) -> SnapshotFeature {
    let SnapshotFrame {
        config,
        uniform,
        slot,
    } = input;
    let snapshots =
        slots.get_or_insert_with(|| std::array::from_fn(|_| Snapshots::new(device, config)));
    let snapshot = &mut snapshots[slot];
    request.ensure_depths(snapshot, device, config);
    SnapshotFeature {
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
    }
}

/// The executor of the snapshots a planned frame requested, from its planned passes and views.
///
/// # Errors
/// When the Opaque pass cannot be snapshotted as the request asks.
pub(crate) fn snapshot_executor(
    device: &wgpu::Device,
    slots: &mut Option<[Snapshots; 3]>,
    input: SnapshotFrame<'_>,
    views: &[AttachmentView],
    routing: &OpaqueRouting<'_>,
    request: SnapshotRequest,
) -> Result<Option<SnapshotFeature>, FrameError> {
    if !request.any() {
        return Ok(None);
    }
    let (color, depth) = sources(routing.select()?.pass, views, input.config, request)?;
    Ok(Some(executor(
        device,
        slots,
        input,
        SnapshotSources {
            color: color.as_ref(),
            depth: depth.as_ref(),
        },
        request,
    )))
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
    routing: &OpaqueRouting<'_>,
    request: SnapshotRequest,
) -> Result<SnapshotPlan, FrameError> {
    if !request.any() {
        return Ok(SnapshotPlan {
            request,
            drawing: None,
        });
    }
    let PassPlanMut { passes, views } = plan;
    let (color, depth) = sources(routing.select()?.pass, views, input.config, request)?;
    let feature = executor(
        device,
        slots,
        input,
        SnapshotSources {
            color: color.as_ref(),
            depth: depth.as_ref(),
        },
        request,
    );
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

#[test]
fn a_caller_owned_resource_name_does_not_request_pre_alpha_depth() {
    let reads = [ResourceRef::new(super::snapshots::BEFORE_ALPHA_DEPTH)];
    assert_eq!(snapshot_request(&reads), SnapshotRequest::default());
    assert_eq!(
        stock_snapshot_request(true, false, true),
        SnapshotRequest {
            color: true,
            depths: DepthWrites {
                linear: true,
                post_water: true,
                before_alpha: true,
            },
            device: DeviceCopies::default(),
        }
    );
}

#[test]
fn snapshot_exact_stock_reads() {
    let request = |ssr, water, alpha| stock_snapshot_request(ssr, water, alpha);
    assert_eq!(
        request(false, true, false),
        SnapshotRequest {
            color: true,
            depths: DepthWrites {
                linear: true,
                post_water: true,
                before_alpha: false
            },
            device: DeviceCopies::default(),
        }
    );
    assert_eq!(
        request(true, false, false),
        SnapshotRequest {
            color: true,
            depths: DepthWrites {
                linear: true,
                post_water: true,
                before_alpha: false
            },
            device: DeviceCopies::default(),
        }
    );
    assert_eq!(
        request(true, false, true),
        SnapshotRequest {
            color: true,
            depths: DepthWrites {
                linear: true,
                post_water: true,
                before_alpha: true
            },
            device: DeviceCopies::default(),
        }
    );
    assert_eq!(request(false, false, false), SnapshotRequest::default());
}
