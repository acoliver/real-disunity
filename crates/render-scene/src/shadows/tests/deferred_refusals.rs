//! Failures a caller can trigger on the deferred route are returned before anything changes: a
//! declared pipeline the runtime refuses before any pass opens, a mesh replacement the resident
//! unpack uniforms cannot serve before the mesh is touched, and a lit route planned without the
//! opaque pass it composes with before anything is scheduled.
use super::declared_casters::{
    TintedPass, declared_scene, declared_scene_with_scale, expected_missing_import, programs,
    register_set1_program, scheduled_frame, set1_program, set1_renderer,
};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::deferred_lighting::lit_route;
use super::fixture::{settings, view};
use super::*;
use crate::scene_metadata::EXECUTED_PASSES;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeatureDeclaration, FrameError, PassDeclaration,
    PostError,
};

pub(super) fn forget_executed_passes() {
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
}

pub(super) fn executed_passes() -> Vec<PassSlot> {
    EXECUTED_PASSES.with_borrow_mut(std::mem::take)
}

/// The frame's result and the passes that drew while it was encoded.
fn observed_frame(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
) -> (Result<(), FrameError>, Vec<PassSlot>) {
    forget_executed_passes();
    let result = scheduled_frame(renderer, scheduler, context);
    (result, executed_passes())
}

#[test]
fn a_gbuffer_refusal_arrives_before_any_pass_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = set1_renderer(&context, TintedPass::Gbuffer, true);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let (first, drawn) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(first, Ok(()));
    assert!(!drawn.is_empty(), "a frame that succeeds draws its passes");
    assert!(
        drawn.contains(&PassSlot::DeferredGbuffer),
        "the successful frame draws its G-buffer"
    );

    // Without a route no pass reads the G-buffer program, so its refusal is not the frame's.
    renderer.scene_mut().set_deferred_route(None);
    register_set1_program(&mut renderer, &context, TintedPass::Gbuffer, false);
    let (unrouted, _) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(unrouted, Ok(()));

    renderer.scene_mut().set_deferred_route(Some(route()));
    let (refused, drawn) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(drawn, Vec::new(), "a pass drew in the refused frame");
    assert_eq!(refused, Err(expected_missing_import("objects")));
}

#[test]
fn a_caster_refusal_arrives_before_any_pass_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = set1_renderer(&context, TintedPass::Casters, true);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let (first, drawn) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(first, Ok(()));
    assert!(!drawn.is_empty(), "a frame that succeeds draws its passes");

    // A frame without shadow passes casts nothing, so the caster's refusal is not the frame's.
    renderer.set_shadows_enabled(false);
    register_set1_program(&mut renderer, &context, TintedPass::Casters, false);
    let (unshadowed, _) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(unshadowed, Ok(()));

    renderer.set_shadows_enabled(true);
    let (refused, drawn) = observed_frame(&mut renderer, &mut scheduler, &context);
    assert_eq!(drawn, Vec::new(), "a pass drew in the refused frame");
    assert_eq!(refused, Err(expected_missing_import("objects")));
}

#[test]
fn an_unshadowed_gbuffer_refusal_arrives_before_any_pass_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    let register = |gpu: &mut crate::draw::SceneGpu, has_import| {
        let mut programs = crate::object::GameMaterialPrograms::default();
        programs.register(set1_program(&context, TintedPass::Gbuffer, has_import));
        gpu.set_game_material_programs(&programs).unwrap();
    };
    register(&mut gpu, false);
    gpu.set_deferred_route(Some(route()));
    let frame = crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap();
    gpu.set_frame(context.submission(), frame);

    forget_executed_passes();
    let refused = target.render(&context, &mut gpu, &pipelines);
    let drawn = executed_passes();
    assert_eq!(drawn, Vec::new(), "a pass drew in the refused frame");
    let Err(crate::offscreen::OffscreenError::Post(PostError::Frame(error))) = refused else {
        panic!("the frame was not refused by its schedule");
    };
    assert_eq!(error, expected_missing_import("objects"));

    register(&mut gpu, true);
    target.render(&context, &mut gpu, &pipelines).unwrap();
    let drawn = executed_passes();
    assert!(
        drawn.contains(&PassSlot::DeferredGbuffer),
        "the successful frame draws its G-buffer"
    );
    let albedo = gpu.gbuffer_texture(0).unwrap();
    let covered = read_rgba8(&context, &albedo)
        .iter()
        .filter(|&&texel| texel == ALBEDO)
        .count();
    assert!(covered > 16, "the declared quad covers {covered} texels");
}

/// A square of half extent `half` metres in the 12-byte position format, without an unpack
/// value.
fn unpacked_square(half: f32) -> SceneMesh {
    let bytes: Vec<u8> = [[-half, -half], [half, -half], [half, half], [-half, half]]
        .into_iter()
        .flat_map(|[x, y]| [x, y, 0.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: None,
        },
        vec![0, 1, 2, 0, 2, 3].into(),
        ([-300, -300, 0], [300, 300, 0]),
    );
    SceneMesh::new(vec![lod]).unwrap()
}

/// The covered texels of the albedo target of one frame.
fn gbuffer_frame(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    scheduled_frame(renderer, &mut scheduler, context).unwrap();
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(context, &albedo)
}

/// Replaces the mesh at `handle` of the resident scene, which `source` describes.
fn replace_mesh(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    source: &RenderScene,
    handle: MeshHandle,
    mesh: SceneMesh,
) -> Result<(), crate::draw::DrawError> {
    let replacements = worldrunner_render_plan::SceneReplacements {
        meshes: vec![(handle, mesh)],
        ..Default::default()
    };
    let prepared = crate::draw::PreparedReplacements::new(source, &replacements).unwrap();
    let (scene, pipelines) = renderer.scene_and_pipelines_mut();
    scene.replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
}

fn covered(texels: &[[u8; 4]]) -> usize {
    texels.iter().filter(|&&texel| texel == ALBEDO).count()
}

#[test]
fn a_replacement_that_changes_a_declared_unpack_value_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = declared_scene();
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let before = gbuffer_frame(&mut renderer, &context);
    assert!(covered(&before) > 16, "the declared quad is visible");

    let handle = MeshHandle::from_raw(1);
    let rescaled = declared_scene_with_scale(4.0).geometry().meshes()[1].clone();
    source
        .clone()
        .replace_mesh(handle, rescaled.clone())
        .unwrap();
    let refused = replace_mesh(&mut renderer, &context, &source, handle, rescaled);
    assert!(
        matches!(
            refused,
            Err(crate::draw::DrawError::NeedsRebuild {
                item: "mesh",
                index: 1,
                reason: "its declared unpack value differs from the one written at upload",
            })
        ),
        "{refused:?}"
    );
    assert_eq!(gbuffer_frame(&mut renderer, &context), before);

    // Vertices may change: an absent unpack value is the one the resident slot holds.
    let smaller = unpacked_square(0.15);
    replace_mesh(&mut renderer, &context, &source, handle, smaller).unwrap();
    let after = covered(&gbuffer_frame(&mut renderer, &context));
    assert!(
        after > 0 && after < covered(&before),
        "the smaller square covers {after} texels"
    );
}

/// A scene attachment of the opaque pass, which clears.
fn attachment(name: &'static str, format: wgpu::TextureFormat) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource: ResourceRef::new(name),
        format,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn opaque_pass(color: bool, depth: bool) -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = color.then(|| attachment("scene color", wgpu::TextureFormat::Rgba8Unorm));
    pass.depth = depth.then(|| attachment("scene depth", wgpu::TextureFormat::Depth32Float));
    pass
}

/// Plans the G-buffer of a lit route into a frame holding `frame` and expects `expected`, with
/// the passes, views, declaration and route targets left as they were.
fn refuse_lit_plan(frame: &[PassDeclaration], expected: FrameError) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    let mut passes = frame.to_vec();
    let mut views = Vec::new();
    let empty = FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    let mut declaration = empty.clone();
    let result = renderer.scene_mut().plan_gbuffer(
        context.device(),
        [8, 8],
        &mut passes,
        &mut views,
        &mut declaration,
    );
    assert_eq!(
        format!("{result:?}"),
        format!("{:?}", Err::<(), _>(expected))
    );
    assert_eq!(passes, frame);
    assert!(views.is_empty());
    assert_eq!(declaration, empty);
    assert!(renderer.scene_mut().route_texture("albedo").is_none());
}

#[test]
fn lighting_without_an_opaque_pass_is_refused_before_anything_changes() {
    refuse_lit_plan(
        &[],
        FrameError::MissingPass(PassEntry::new(PassSlot::Opaque)),
    );
}

#[test]
fn lighting_without_opaque_colour_is_refused_before_anything_changes() {
    refuse_lit_plan(
        &[opaque_pass(false, true)],
        FrameError::AttachmentContract(PassEntry::new(PassSlot::Opaque)),
    );
}

#[test]
fn lighting_without_opaque_depth_is_refused_before_anything_changes() {
    refuse_lit_plan(
        &[opaque_pass(true, false)],
        FrameError::AttachmentContract(PassEntry::new(PassSlot::Opaque)),
    );
}
