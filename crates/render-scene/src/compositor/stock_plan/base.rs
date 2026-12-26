//! The base passes of a scene frame without shadows: the opaque pass, its velocity attachment and
//! the celestial pass, with the declaration of the scene feature that draws in them.
use crate::compositor::{FrameRenderer, SceneFeature, attachment, attachment_resource};
use crate::draw::{GbufferFrame, SceneGpu};
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, FeatureDeclaration, FrameError, PassDeclaration, PassEntry,
    PassSlot,
};

/// What the unshadowed base is authored from.
#[derive(Clone, Copy)]
pub(crate) struct SceneInputs<'a> {
    pub gpu: &'a crate::draw::SceneGpu,
    pub pipelines: &'a crate::renderer::ScenePipelines,
    pub color: &'a AttachmentView,
    pub depth: &'a AttachmentView,
    pub velocity: Option<&'a AttachmentView>,
    pub depth_mode: crate::renderer::depth::DepthMode,
}

/// The authored base of a scene frame.
pub(crate) struct Base {
    pub mesh_alpha: bool,
    pub declaration: FeatureDeclaration,
    pub passes: Vec<PassDeclaration>,
    pub views: Vec<AttachmentView>,
}

/// Authors the passes of an unshadowed scene frame: Opaque with its colour, depth and velocity,
/// and the celestial pass, with the declaration of the scene feature and the screen-space
/// geometry.
///
/// # Errors
/// When an attachment cannot be viewed as declared.
pub(crate) fn unshadowed(
    renderer: &FrameRenderer,
    device: &wgpu::Device,
    scene: &SceneInputs<'_>,
) -> Result<Base, FrameError> {
    let SceneInputs {
        gpu,
        pipelines,
        color,
        depth,
        velocity,
        depth_mode,
    } = *scene;
    let frame = renderer.gbuffer_frame(gpu, color.size(), None)?;
    let color_id = attachment_resource("scene color", color);
    let depth_id = renderer.route_depth_resource(depth, frame.depth.as_ref())?;
    let mut opaque = PassDeclaration::new(PassSlot::Opaque);
    opaque.color = Some(renderer.color_attachment(color_id, color));
    opaque.depth = Some(attachment(depth_id, depth, true));
    let uses_prepass_depth = frame
        .depth
        .as_ref()
        .is_some_and(|source| source.texture() == depth.texture());
    if depth_mode == crate::renderer::depth::DepthMode::Reuse || uses_prepass_depth {
        opaque.depth.as_mut().expect("scene depth").load = AttachmentLoad::Load;
    }
    let mut declaration = SceneFeature::declaration(pipelines);
    if let Some(screen) = &renderer.ssao {
        crate::ssao::passes::geometry_declaration(&mut declaration, screen);
    }
    let mut views = vec![
        color.with_resource(color_id)?,
        depth.with_resource(depth_id)?,
    ];
    crate::compositor::declare_velocity(&mut opaque, &mut views, velocity)?;
    let mut passes = vec![opaque];
    let blend_depth_write = gpu.blend_depth_write();
    if let Some(depth_write) = blend_depth_write {
        declare_blends(depth_write, &mut passes, &mut declaration, []);
    }
    let mut base = Base {
        mesh_alpha: blend_depth_write.is_some(),
        declaration,
        passes,
        views,
    };
    plan_objects(gpu, device, &frame, &mut base)?;
    Ok(base)
}

pub(super) fn declare_blends(
    depth_write: bool,
    passes: &mut Vec<PassDeclaration>,
    declaration: &mut FeatureDeclaration,
    reads: impl IntoIterator<Item = worldrunner_render_post::ResourceRef>,
) {
    let opaque = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Opaque)
        .expect("opaque pass");
    let mut color = opaque.color.clone().expect("opaque colour");
    color.load = AttachmentLoad::Load;
    color.store = wgpu::StoreOp::Store;
    let mut depth = opaque.depth.clone().expect("opaque depth");
    depth.load = AttachmentLoad::Load;
    depth.store = wgpu::StoreOp::Store;
    depth.read_only = !depth_write;
    let stock = PassEntry::STOCK_MESH_ALPHA;
    let mut pass = PassDeclaration::nth(stock.slot(), stock.occurrence());
    let mut feature = worldrunner_render_post::FeaturePass::nth(stock.slot(), stock.occurrence());
    feature.color_format = Some(color.format);
    feature.depth_format = Some(depth.format);
    feature.samples = color.samples;
    feature.reads.extend(reads);
    pass.color = Some(color);
    pass.depth = Some(depth);
    passes.push(pass);
    declaration.passes.push(feature);
}

pub(super) fn plan_objects(
    gpu: &SceneGpu,
    device: &wgpu::Device,
    frame: &GbufferFrame,
    base: &mut Base,
) -> Result<(), FrameError> {
    gpu.plan_celestial(
        device,
        frame.size,
        &mut base.passes,
        &mut base.views,
        &mut base.declaration,
    )?;
    gpu.plan_route(
        device,
        frame,
        &mut base.passes,
        &mut base.views,
        &mut base.declaration,
    )
}
