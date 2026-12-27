//! Draw lists and clears: the records a scripted frame is made of.
//!
//! A list draws the items it names into the attachments it names, with the view values it carries
//! and the globals in force at its place in the frame, and keeps what the attachments hold. A clear
//! sets the parts of the attachments it names. Each is one raster pass.

use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferView, ColorAttachment, DepthAttachment, RasterId, RasterPass, TextureRange,
};

use crate::ids::{MaterialId, TextureId};
use crate::packet::{MAX_COLOR_ATTACHMENTS, TargetSignature};

use super::ListDraws;
use super::depth_range;
use super::dots;
use super::error::OffscreenError;
use super::frame::{
    Attachment, Attachments, Clear, DrawList, IndirectArgs, Instances, ListDraw, OffscreenFrame,
};
use super::frame_draws::{CameraDrawIndex, FrameDraws};
use super::list_globals::GlobalReads;
use super::plan::Services;
use super::raster::{self, PassRaster};
use super::steps::{
    Globals, Look, Step, planned_draw, push_use, raster_id, require_render_texture,
};
use super::textures::TextureTable;
use super::vertices;

/// What a pass does with its attachments before it draws: the color and the depth to clear to,
/// or `None` to keep what they hold.
pub(super) struct Loads {
    pub(super) color: Option<[f64; 4]>,
    pub(super) depth: Option<f32>,
}

/// The side of a mip of a texture of `size`.
fn size_at(size: [u32; 2], mip: u32) -> [u32; 2] {
    size.map(|side| (side >> mip).max(1))
}

/// The attachments a pass can use. Several colors must each have color storage and one size at
/// their mip, and none may repeat; a depth buffer under a color texture has one mip, and one of
/// another size than the color cannot go with it, so a pass whose depth does not fit is drawn
/// without it.
pub(super) fn usable(
    svc: &Services<'_>,
    target: Attachments,
) -> Result<Attachments, OffscreenError> {
    if target.colors.len() > MAX_COLOR_ATTACHMENTS {
        return Err(OffscreenError::ColorTargets {
            count: target.colors.len(),
        });
    }
    for attachment in target.colors.iter().chain(&target.depth) {
        require_render_texture(svc, attachment.texture)?;
        if attachment.mip >= svc.textures.get(attachment.texture)?.mips {
            return Err(OffscreenError::NoSuchSubresource {
                texture: attachment.texture,
                mip: attachment.mip,
                element: 0,
            });
        }
    }
    check_colors(svc, &target.colors)?;
    let Some(depth) = target.depth else {
        return Ok(target);
    };
    let info = svc.textures.get(depth.texture)?;
    let mut fits = info.color.is_none() || depth.mip == 0;
    if let (true, Some(color)) = (fits, target.colors.first()) {
        let held = svc.textures.get(color.texture)?;
        fits =
            held.color.is_none() || size_at(info.size, depth.mip) == size_at(held.size, color.mip);
    }
    Ok(Attachments {
        depth: fits.then_some(depth),
        ..target
    })
}

/// Checks that the colors of a pass can be drawn into together: with two or more, each has color
/// storage and the size the first has at its mip, and none is a mip of a texture another is.
fn check_colors(svc: &Services<'_>, colors: &[Attachment]) -> Result<(), OffscreenError> {
    for (index, attachment) in colors.iter().enumerate() {
        if colors[..index].contains(attachment) {
            return Err(OffscreenError::ColorTargetRepeated {
                texture: attachment.texture,
                mip: attachment.mip,
            });
        }
    }
    let [first, _, ..] = colors else {
        return Ok(());
    };
    let first_size = size_at(svc.textures.get(first.texture)?.size, first.mip);
    for attachment in colors {
        let info = svc.textures.get(attachment.texture)?;
        if info.color.is_none() {
            return Err(OffscreenError::ColorTargetWithoutColor(attachment.texture));
        }
        let size = size_at(info.size, attachment.mip);
        if size != first_size {
            return Err(OffscreenError::ColorTargetsDiffer {
                first: first.texture,
                first_size,
                texture: attachment.texture,
                size,
            });
        }
    }
    Ok(())
}

/// The formats of a pass over `target`.
pub(super) fn signature(
    svc: &Services<'_>,
    target: &Attachments,
) -> Result<TargetSignature, OffscreenError> {
    let mut colors = Vec::new();
    for attachment in &target.colors {
        let info = svc.textures.get(attachment.texture)?;
        if info.color.is_some() {
            colors.push(info.format);
        }
    }
    let depth = match target.depth {
        Some(attachment) => svc.textures.get(attachment.texture)?.depth_format,
        None => None,
    };
    Ok(match (colors.as_slice(), depth) {
        ([], Some(depth)) => TargetSignature::depth_attachment(depth, 1)?,
        ([], None) => {
            return Err(OffscreenError::Unknown(
                "a color or depth buffer to draw into".to_owned(),
            ));
        }
        (colors, depth) => TargetSignature::attachments(colors, depth, 1)?,
    })
}

/// An attachment's immutable view. The record key covers each texture's identity, allocations,
/// generation and requested mip. Depth paired with color always uses mip zero.
struct AttachmentView {
    texture: TextureId,
    range: TextureRange,
    depth: bool,
}

pub(super) struct AttachmentViews(Vec<AttachmentView>);

impl AttachmentViews {
    fn describe(textures: &TextureTable, target: &Attachments) -> Result<Self, OffscreenError> {
        let view = |texture, mip, depth| AttachmentView {
            texture,
            range: TextureRange::single(mip, 0, wgpu::TextureAspect::All),
            depth,
        };
        let mut views = Vec::new();
        for color in &target.colors {
            if textures.get(color.texture)?.color.is_some() {
                views.push(view(color.texture, color.mip, false));
            }
        }
        if let Some(depth) = target.depth {
            let info = textures.get(depth.texture)?;
            if info.depth.is_some() {
                let mip = if info.color.is_some() { 0 } else { depth.mip };
                views.push(view(depth.texture, mip, true));
            }
        }
        Ok(Self(views))
    }
}

/// A current allocation for each attachment descriptor, used for feedback checks and writes.
pub(super) struct Written {
    descriptions: Arc<AttachmentViews>,
    allocations: Vec<AllocationKey>,
}

impl Written {
    fn iter(&self) -> impl Iterator<Item = (&AttachmentView, AllocationKey)> {
        self.descriptions
            .0
            .iter()
            .zip(self.allocations.iter().copied())
    }
}

pub(super) fn written(
    svc: &mut Services<'_>,
    target: &Attachments,
) -> Result<Written, OffscreenError> {
    let descriptions = if let Some(views) = svc.planning()?.attachment_views()?.clone() {
        if let Some(metrics) = svc.metrics {
            metrics
                .descriptions_reused
                .set(metrics.descriptions_reused.get() + 1);
        }
        views
    } else {
        let views = Arc::new(AttachmentViews::describe(svc.textures, target)?);
        svc.runtime.counters.attachments_described(1);
        if let Some(metrics) = svc.metrics {
            metrics
                .descriptions_rebuilt
                .set(metrics.descriptions_rebuilt.get() + 1);
        }
        *svc.planning()?.attachment_views()? = Some(views.clone());
        views
    };
    let allocations = descriptions
        .0
        .iter()
        .map(|view| {
            let (imported, _) = svc.import(view.texture)?;
            let key = if view.depth {
                imported.depth
            } else {
                imported.color
            };
            key.ok_or(OffscreenError::NoColorAttachment(view.texture))
        })
        .collect::<Result<_, _>>()?;
    Ok(Written {
        descriptions,
        allocations,
    })
}

/// `draw`, or the refusal naming the texture when it samples levels of a texture that its pass
/// writes. The contract refuses such a pass whole, so the draw is left out where it is planned.
pub(super) fn refuse_feedback(
    draws: &FrameDraws,
    draw: CameraDrawIndex,
    written: &Written,
) -> Result<CameraDrawIndex, OffscreenError> {
    for usage in draws.sampled_uses(draws.camera[draw.0].plan) {
        let view = &usage.view;
        let looped = written
            .iter()
            .find(|(cell, key)| *key == view.allocation() && cell.range.overlaps(view.range()));
        if let Some((cell, _)) = looped {
            return Err(OffscreenError::FeedbackLoop(cell.texture));
        }
    }
    Ok(draw)
}

/// The texture a list's counts are kept under: its color, or its depth when it has no color.
fn primary(target: &Attachments) -> Option<TextureId> {
    target
        .colors
        .first()
        .or(target.depth.as_ref())
        .map(|attachment| attachment.texture)
}

/// The raster pass over `target`: it clears the parts `loads` names and loads the rest, and reads
/// every texture its draws sample.
pub(super) fn attachments_pass(
    svc: &mut Services<'_>,
    id: RasterId,
    written: &Written,
    loads: &Loads,
    draws: Range<usize>,
) -> Result<RasterPass, OffscreenError> {
    let mut uses = Vec::new();
    for draw in &svc.draws.camera[draws] {
        for usage in svc.draws.sampled_uses(draw.plan) {
            push_use(&mut uses, usage.clone());
        }
    }
    let mut colors = Vec::new();
    let mut depth = None;
    for (attachment, key) in written.iter() {
        let (view, before) = write_attachment(svc, attachment, key)?;
        if attachment.depth {
            depth = Some(DepthAttachment {
                view,
                before: loads.depth.is_none().then_some(before),
                load: loads.depth.map_or(AttachmentLoad::Load, |value| {
                    AttachmentLoad::ClearDepth(depth_range::depth_clear(value))
                }),
                store: wgpu::StoreOp::Store,
                read_only: false,
            });
        } else {
            let load = loads.color.map_or(AttachmentLoad::Load, |c| {
                AttachmentLoad::ClearColor(wgpu::Color {
                    r: c[0],
                    g: c[1],
                    b: c[2],
                    a: c[3],
                })
            });
            colors.push(Some(ColorAttachment {
                view,
                before: loads.color.is_none().then_some(before),
                load,
                store: wgpu::StoreOp::Store,
                resolve: None,
            }));
        }
    }
    Ok(RasterPass {
        id,
        colors,
        depth,
        uses: uses.into(),
        bindings: Vec::new(),
    })
}

fn write_attachment(
    svc: &mut Services<'_>,
    attachment: &AttachmentView,
    key: AllocationKey,
) -> Result<(worldrunner_render_post::contracts::CheckedView, u32), OffscreenError> {
    let range = &attachment.range;
    let cell = (range.mips.start, range.layers.start);
    let (before, after) = svc.tracker.write(key, cell.0, cell.1);
    svc.journal.write(key, cell, before);
    let view = svc.tracker.shared_view(key, range.clone(), after, None)?;
    Ok((view, before))
}

/// A clear of the parts of the attachments it names, or nothing when none of them has the part.
pub(super) fn clear_step(
    svc: &mut Services<'_>,
    index: usize,
    target: Attachments,
    clear: &Clear,
) -> Result<Option<Step>, OffscreenError> {
    let target = usable(svc, target)?;
    let mut has_color = false;
    for attachment in &target.colors {
        has_color |= svc.textures.get(attachment.texture)?.color.is_some();
    }
    let has_depth = match target.depth {
        Some(attachment) => svc.textures.get(attachment.texture)?.depth_format.is_some(),
        None => false,
    };
    let loads = Loads {
        color: clear.color.filter(|_| has_color),
        depth: clear.depth.filter(|_| has_depth),
    };
    if loads.color.is_none() && loads.depth.is_none() {
        return Ok(None);
    }
    let cells = written(svc, &target)?;
    let pass = attachments_pass(
        svc,
        raster_id("offscreen clear", index),
        &cells,
        &loads,
        0..0,
    )?;
    Ok(Some(Step::Camera {
        id: pass.id,
        pass: Box::new(pass),
        draws: 0..0,
    }))
}

/// The size in texels of the attachments of `target`: of the first color at its mip, or of the
/// depth when it has no color.
pub(super) fn target_size(
    svc: &Services<'_>,
    target: &Attachments,
) -> Result<[u32; 2], OffscreenError> {
    let attachment = target
        .colors
        .first()
        .or(target.depth.as_ref())
        .ok_or_else(|| {
            OffscreenError::Unknown("a color or depth buffer to draw into".to_owned())
        })?;
    Ok(size_at(
        svc.textures.get(attachment.texture)?.size,
        attachment.mip,
    ))
}

/// The draws the items of `list` plan to, in order, each with the raster state `raster` and the
/// formats of `signature`.
fn list_draws(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    globals: Globals<'_>,
    list: &DrawList,
    (signature, raster, cells): (TargetSignature, PassRaster, &Written),
    reads: &mut GlobalReads,
) -> Result<Range<usize>, OffscreenError> {
    let start = svc.draws.reserve(list.draws.len());
    for (position, item) in list.draws.iter().enumerate() {
        svc.lists.repack.at_item(position);
        let renderer = frame
            .renderers
            .get(&item.renderer)
            .ok_or_else(|| OffscreenError::Unknown(format!("renderer {:?}", item.renderer)))?;
        let Some(material) = item
            .material
            .or_else(|| renderer.materials.get(item.slot).copied())
        else {
            *reads = GlobalReads::All;
            continue;
        };
        let look = Look {
            camera_ui: list.camera_ui,
            selector: &item.pass,
            values: &list.values,
            own: Some(&item.per_draw),
            front_face: list.front_face,
            globals,
            signature,
            written: cells,
            dots: None,
        };
        let before = svc.draws.camera.len();
        if item_draws(svc, frame, &look, material, item)? {
            reads.add_item(
                svc,
                frame,
                item,
                (&list.values, globals.layer),
                &svc.draws.camera[before..],
            );
        } else {
            *reads = GlobalReads::All;
        }
        for draw in &mut svc.draws.camera[before..] {
            draw.raster = raster;
        }
    }
    Ok(start..svc.draws.camera.len())
}

/// Plans one item and reports whether it emitted draws covering all its instances.
fn item_draws(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    look: &Look<'_>,
    material: MaterialId,
    item: &ListDraw,
) -> Result<bool, OffscreenError> {
    let object = (material, item.renderer, item.slot);
    match &item.instances {
        Instances::Count(0) => Ok(false),
        Instances::Count(count) => {
            let Some(index) = planned_draw(svc, frame, look, object)? else {
                return Ok(false);
            };
            svc.draws.camera[index.0].instances = 0..*count;
            Ok(true)
        }
        Instances::Dots(batch) => dots::draws(svc, frame, look, object, batch),
        // The count is in the buffer, but the globals the draw reads do not depend on it.
        Instances::Indirect(args) => {
            if !svc.runtime.supports_indirect_draws() {
                return Err(OffscreenError::Refused(
                    "this device cannot draw with an instance count a buffer holds".to_owned(),
                ));
            }
            let Some(index) = planned_draw(svc, frame, look, object)? else {
                return Ok(false);
            };
            let view = args_view(svc, args)?;
            let draw = &mut svc.draws.camera[index.0];
            draw.instances = 0..1;
            draw.indirect = Some(view);
            Ok(true)
        }
    }
}

/// The 20 bytes of draw args at `args`, read at the version the build's dispatches have left.
fn args_view(svc: &mut Services<'_>, args: &IndirectArgs) -> Result<BufferView, OffscreenError> {
    const ARGS_BYTES: u64 = 20;
    let size = svc.runtime.gpu_buffer(args.buffer)?.size();
    if !args.offset.is_multiple_of(4) || args.offset.saturating_add(ARGS_BYTES) > size {
        return Err(OffscreenError::Refused(format!(
            "draw args at byte {} of a buffer of {size} bytes need 20 bytes at a multiple of 4",
            args.offset
        )));
    }
    let key = vertices::import(svc, args.buffer)?;
    let version = svc.tracker.buffer_version(key);
    Ok(svc
        .tracker
        .buffer_view(key, args.offset..args.offset + ARGS_BYTES, version)?)
}

/// A list: the draws the items plan to, in order, into the attachments, loading what they hold. A
/// scissor with no texel in it leaves nothing to draw.
pub(super) fn list_step(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    index: usize,
    globals: Globals<'_>,
    list: &DrawList,
    reads: &mut GlobalReads,
) -> Result<Step, OffscreenError> {
    let target = usable(svc, list.target.clone())?;
    let signature = signature(svc, &target)?;
    let size = target_size(svc, &target)?;
    let cells = written(svc, &target)?;
    let (unmatched, missing_texture, missing_channel, feedback_loop) = (
        svc.counts.unmatched,
        svc.counts.missing_texture,
        svc.counts.missing_channel,
        svc.counts.feedback_loop,
    );
    let draws = if let Some(raster) = raster::resolve(&list.raster, size) {
        list_draws(
            svc,
            frame,
            globals,
            list,
            (signature, raster, &cells),
            reads,
        )?
    } else {
        if !list.draws.is_empty() {
            *reads = GlobalReads::All;
        }
        0..0
    };
    svc.counts.current = super::CameraCauses::default();
    if let Some(texture) = primary(&target) {
        svc.counts.lists.push(ListDraws {
            target: texture,
            drawn: draws.len(),
            unmatched: svc.counts.unmatched - unmatched,
            missing_texture: svc.counts.missing_texture - missing_texture,
            missing_channel: svc.counts.missing_channel - missing_channel,
            feedback_loop: svc.counts.feedback_loop - feedback_loop,
        });
    }
    let loads = Loads {
        color: None,
        depth: None,
    };
    let pass = attachments_pass(
        svc,
        raster_id("offscreen list", index),
        &cells,
        &loads,
        draws.clone(),
    )?;
    Ok(Step::Camera {
        id: pass.id,
        pass: Box::new(pass),
        draws,
    })
}
