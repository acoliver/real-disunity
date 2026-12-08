//! The steps of a blit and of a texture copy: a blit with a material waits for the constants
//! buffer, a plain blit and a copy are ready as they are planned.

use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{
    ColorAttachment, RasterId, TextureCopy, TypedOperation, TypedWork,
};

use crate::ids::{MaterialId, MeshId, TextureId};
use crate::layers::{Layers, PropertyLayer, TextureInput};
use crate::unity::shader::PassSelector;

use super::error::OffscreenError;
use super::frame::{OffscreenFrame, Record};
use super::plan::{DrawPlan, DrawSpec, Services};
use super::resample::resample_step;
use super::steps::{Globals, Step, keywords, raster_id, require_render_texture};
use super::textures::TextureInfo;
use super::vertices::VertexPlan;

/// A blit with a material, whose bindings wait for the constants buffer.
pub(super) struct BlitStep {
    pub(super) id: RasterId,
    pub(super) colors: Vec<Option<ColorAttachment>>,
    pub(super) plan: DrawPlan,
    pub(super) vertices: VertexPlan,
    pub(super) count: u32,
}

pub(super) fn blit_step(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    index: usize,
    globals: Globals<'_>,
    (source, target): (TextureId, TextureId),
    (material, pass): (Option<MaterialId>, usize),
) -> Result<Step, OffscreenError> {
    require_render_texture(svc, target)?;
    let Some(material_id) = material else {
        return plain_blit(svc, index, source, target);
    };
    let material = frame
        .materials
        .get(&material_id)
        .ok_or(OffscreenError::UnknownMaterial(material_id))?;
    let shader = material
        .shader
        .ok_or(OffscreenError::NoShader(material_id))?;
    let mesh = frame.blit_mesh.ok_or(OffscreenError::NoBlitMesh)?;
    let overlay = source_layer(svc, frame, source)?;
    let layers = [
        &overlay,
        &material.properties,
        &material.fallback,
        globals.layer,
        &material.below_globals,
    ];
    let spec = DrawSpec {
        shader,
        source: super::selection::DrawSource::Blit(material_id, mesh),
        keywords: keywords(material, globals),
        selector: PassSelector::Index(pass),
        layers: Layers::new(&layers),
        dots: None,
    };
    let (plan, vertices) = svc.plan_program(&spec)?;
    svc.counts.note_defaulted(&vertices.defaulted);
    svc.counts.note_stand_ins(&plan.stand_ins);
    svc.keep_unset(&plan);
    let count = blit_vertex_count(svc, mesh)?;
    let (imported, _) = svc.import(target)?;
    let color = imported
        .color
        .ok_or(OffscreenError::NoColorAttachment(target))?;
    let (before, after) = svc.tracker.write(color, 0, 0);
    let view = svc
        .tracker
        .cell_view(color, (0, 0), wgpu::TextureAspect::All, after)?;
    let colors = vec![Some(ColorAttachment {
        view,
        before: Some(before),
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        resolve: None,
    })];
    Ok(Step::Blit(BlitStep {
        id: raster_id("offscreen blit", index),
        colors,
        plan,
        vertices,
        count,
    }))
}

/// The layer a blit adds above the material: the frame's blit values and the source under the main
/// texture name. Its texel size comes from the fill every draw gets (see the `texel_size` module).
fn source_layer(
    svc: &Services<'_>,
    frame: &OffscreenFrame,
    source: TextureId,
) -> Result<PropertyLayer, OffscreenError> {
    svc.textures.get(source)?;
    let mut layer = frame.blit_values.clone();
    layer.textures.insert(
        frame.main_texture.clone(),
        TextureInput {
            texture: source,
            sampler: None,
        },
    );
    Ok(layer)
}

fn blit_vertex_count(svc: &Services<'_>, mesh: MeshId) -> Result<u32, OffscreenError> {
    let info = svc.meshes.get(mesh)?;
    if info.index.is_some() || info.vertex_count % 3 != 0 {
        return Err(OffscreenError::BadMesh {
            mesh,
            reason: "a blit mesh is triangles with no index buffer".to_owned(),
        });
    }
    Ok(info.vertex_count)
}

/// A blit with no material copies the texture when the sizes and formats agree, and otherwise
/// draws the source over the target.
fn plain_blit(
    svc: &mut Services<'_>,
    index: usize,
    source: TextureId,
    target: TextureId,
) -> Result<Step, OffscreenError> {
    let (from, to) = (svc.textures.get(source)?, svc.textures.get(target)?);
    if from.size != to.size || (from.format != to.format && !depth_conversion(from, to)) {
        return resample_step(svc, index, (source, target));
    }
    copy_cells(
        svc,
        raster_id("offscreen blit", index),
        (source, 0, 0),
        (target, 0, 0),
    )
}

pub(super) fn copy_step(
    svc: &mut Services<'_>,
    index: usize,
    record: &Record,
) -> Result<Step, OffscreenError> {
    if let Record::CopyTexture {
        source,
        source_element,
        source_mip,
        target,
        target_element,
        target_mip,
    } = *record
    {
        require_render_texture(svc, target)?;
        return copy_cells(
            svc,
            raster_id("offscreen copy", index),
            (source, source_mip, source_element),
            (target, target_mip, target_element),
        );
    }
    let Record::CopyTextureRegion {
        source,
        source_element,
        source_mip,
        source_origin,
        target,
        target_element,
        target_mip,
        target_origin,
        extent,
    } = *record
    else {
        unreachable!("only copies are planned here");
    };
    require_render_texture(svc, target)?;
    copy_cells_region(
        svc,
        raster_id("offscreen copy", index),
        (source, source_mip, source_element, source_origin),
        (target, target_mip, target_element, target_origin),
        extent,
    )
}

/// Copies one mip of one element to another, after checking that both exist and agree.
fn copy_cells(
    svc: &mut Services<'_>,
    id: RasterId,
    (source, source_mip, source_element): (TextureId, u32, u32),
    (target, target_mip, target_element): (TextureId, u32, u32),
) -> Result<Step, OffscreenError> {
    let source_size = mip_size(svc.textures.get(source)?, source_mip);
    let target_size = mip_size(svc.textures.get(target)?, target_mip);
    if source_size != target_size {
        return Err(OffscreenError::CopyMismatch {
            from: source,
            to: target,
            reason: format!("the sizes are {source_size:?} and {target_size:?}"),
        });
    }
    copy_cells_region(
        svc,
        id,
        (source, source_mip, source_element, [0, 0]),
        (target, target_mip, target_element, [0, 0]),
        source_size,
    )
}

fn copy_cells_region(
    svc: &mut Services<'_>,
    id: RasterId,
    (source, source_mip, source_element, source_origin): (TextureId, u32, u32, [u32; 2]),
    (target, target_mip, target_element, target_origin): (TextureId, u32, u32, [u32; 2]),
    extent: [u32; 2],
) -> Result<Step, OffscreenError> {
    let (from, to) = (svc.textures.get(source)?, svc.textures.get(target)?);
    let from_size = cell_size(from, (source, source_mip, source_element))?;
    let to_size = cell_size(to, (target, target_mip, target_element))?;
    check_region(
        (source, target),
        (source_origin, from_size),
        (target_origin, to_size),
        extent,
    )?;
    if from.format.remove_srgb_suffix() == to.format.remove_srgb_suffix() {
        return native_copy(
            svc,
            id,
            (source, source_mip, source_element, source_origin),
            (target, target_mip, target_element, target_origin),
            extent,
            from.format,
        );
    }
    if depth_conversion(from, to)
        && source_origin == [0, 0]
        && target_origin == [0, 0]
        && extent == from_size
        && extent == to_size
    {
        return super::depth_copy::plan(
            svc,
            id,
            (source, source_mip, source_element),
            (target, target_mip, target_element),
        );
    }
    Err(OffscreenError::CopyMismatch {
        from: source,
        to: target,
        reason: "the formats differ (depth conversion requires whole levels and a Depth32Float destination)".to_owned(),
    })
}

fn depth_conversion(from: &TextureInfo, to: &TextureInfo) -> bool {
    from.format.has_depth_aspect() && to.format == wgpu::TextureFormat::Depth32Float
}

fn cell_size(
    info: &TextureInfo,
    (texture, mip, element): (TextureId, u32, u32),
) -> Result<[u32; 2], OffscreenError> {
    if mip >= info.mips || element >= info.layers {
        return Err(OffscreenError::NoSuchSubresource {
            texture,
            mip,
            element,
        });
    }
    Ok(mip_size(info, mip))
}

fn mip_size(info: &TextureInfo, mip: u32) -> [u32; 2] {
    info.size
        .map(|side| side.checked_shr(mip).unwrap_or(0).max(1))
}

fn check_region(
    (source, target): (TextureId, TextureId),
    from: ([u32; 2], [u32; 2]),
    to: ([u32; 2], [u32; 2]),
    extent: [u32; 2],
) -> Result<(), OffscreenError> {
    for ((origin, bounds), texture) in [(from, source), (to, target)] {
        if extent.contains(&0)
            || origin
                .iter()
                .zip(extent)
                .zip(bounds)
                .any(|((&o, e), b)| o.checked_add(e).is_none_or(|end| end > b))
        {
            return Err(OffscreenError::CopyMismatch {
                from: source,
                to: target,
                reason: format!("copy region exceeds {texture:?}"),
            });
        }
    }
    Ok(())
}

fn native_copy(
    svc: &mut Services<'_>,
    id: RasterId,
    (source, source_mip, source_element, source_origin): (TextureId, u32, u32, [u32; 2]),
    (target, target_mip, target_element, target_origin): (TextureId, u32, u32, [u32; 2]),
    extent: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<Step, OffscreenError> {
    let (source_imported, _) = svc.import(source)?;
    let (target_imported, _) = svc.import(target)?;
    let read = svc
        .tracker
        .cell(source_imported.primary, source_mip, source_element);
    let (before, written) = svc
        .tracker
        .write(target_imported.primary, target_mip, target_element);
    let aspect = if format.has_stencil_aspect() {
        // A matching combined-format copy must retain both aspects.
        wgpu::TextureAspect::All
    } else {
        super::sampling::sampled_aspect(format)
    };
    let source_view = svc.tracker.cell_view(
        source_imported.primary,
        (source_mip, source_element),
        aspect,
        read,
    )?;
    let target_view = svc.tracker.cell_view(
        target_imported.primary,
        (target_mip, target_element),
        aspect,
        written,
    )?;
    let mut source_copy = TextureCopy::whole(source_view);
    source_copy.origin = source_origin;
    source_copy.extent = extent;
    let mut destination_copy = TextureCopy::whole(target_view);
    destination_copy.origin = target_origin;
    destination_copy.extent = extent;
    destination_copy.before = Some(before);
    Ok(Step::Ready(TypedOperation::new(
        id,
        TypedWork::CopyTexture {
            source: source_copy,
            destination: destination_copy,
        },
    )))
}
