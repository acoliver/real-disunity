use super::declared_casters::{colored_programs, declared_scene};
use super::deferred_lighting::lit_route;
use super::fixture::settings;
use super::impostor::{camera, source};
use super::*;
use crate::offscreen::OffscreenTarget;
use crate::renderer::depth::DepthMode;
use crate::shadows::ShadowedTarget;
use worldrunner_render_plan::{
    SceneImpostor, SceneImpostorLayout, SceneMaterial, SceneMaterialParts, SceneResources,
    SceneTransform, TextureHandle,
};

#[derive(Clone, Copy)]
pub(super) struct Members {
    declared: bool,
    opaque: bool,
    card: bool,
}

impl Members {
    pub(super) const STOCK: Self = Self {
        declared: false,
        opaque: true,
        card: false,
    };
    pub(super) const ALONE: Self = Self {
        declared: true,
        opaque: false,
        card: false,
    };
    pub(super) const NO_CARD: Self = Self {
        declared: true,
        opaque: true,
        card: false,
    };
    pub(super) const FULL: Self = Self {
        declared: true,
        opaque: true,
        card: true,
    };
    pub(super) const BACKGROUND: Self = Self {
        declared: false,
        opaque: false,
        card: false,
    };
    const NO_OPAQUE: Self = Self {
        declared: true,
        opaque: false,
        card: true,
    };
}

struct Rendered {
    pixels: Vec<u8>,
    forward_depth: Option<DepthMode>,
}

pub(super) fn mixed_scene(members: Members) -> RenderScene {
    mixed_scene_at(members, [-457, 0, 2000])
}

pub(super) fn mixed_scene_at(members: Members, stock_position: [i64; 3]) -> RenderScene {
    let base = declared_scene();
    let cards = source(true, [255, 255, 0, 0], false);
    let mut textures = base.resources().textures().to_vec();
    let texture_at = u32::try_from(textures.len()).unwrap();
    textures.extend_from_slice(&cards.resources().textures()[1..]);
    let mut materials = base.resources().materials().to_vec();
    let material_at = u32::try_from(materials.len()).unwrap();
    materials.push(card_material(texture_at));
    let meshes = mixed_meshes(&base, &cards);
    let card_mesh = u32::try_from(meshes.len() - 1).unwrap();
    let objects = mixed_objects(members, &cards, card_mesh, material_at, stock_position);
    let geometry = SceneGeometry::new(meshes, objects)
        .and_then(|geometry| {
            geometry.with_declared_formats(vec![super::declared_casters::position_format()])
        })
        .unwrap();
    let mut effects = super::fixture::effects_parts(600_000);
    effects.ssao = Some(crate::ssr::neutral_ao());
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, materials).unwrap(),
        geometry,
        terrain: None,
        effects: Some(SceneEffects::new(effects).unwrap()),
    })
    .unwrap()
}

fn card_material(texture_at: u32) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(texture_at),
        normal: Some(TextureHandle::from_raw(texture_at + 1)),
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Mask {
            cutoff_micro: 500_000,
        },
        double_sided: true,
    })
    .unwrap()
    .with_impostor(
        SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false)
            .unwrap()
            .with_relief(TextureHandle::from_raw(texture_at + 2), 100)
            .unwrap(),
    )
}

fn mixed_meshes(base: &RenderScene, cards: &RenderScene) -> Vec<SceneMesh> {
    let mut meshes = base.geometry().meshes().to_vec();
    meshes.push(cards.geometry().meshes()[1].clone());
    meshes
}

fn mixed_objects(
    members: Members,
    cards: &RenderScene,
    card_mesh: u32,
    material_at: u32,
    stock_position: [i64; 3],
) -> Vec<SceneObject> {
    let mut objects = Vec::new();
    if members.declared {
        objects.push(
            SceneObject::new(
                SceneTransform::from_uniform_scale([0, 0, 1000], 3_000_000),
                MeshHandle::from_raw(1),
                MaterialHandle::from_raw(1),
            )
            .with_casts_shadow(false),
        );
    }
    if members.opaque {
        objects.push(
            SceneObject::new(
                SceneTransform::from_uniform_scale(stock_position, 90_000),
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            )
            .with_casts_shadow(false),
        );
    }
    if members.card {
        let mut transform = *cards.geometry().objects()[0].transform();
        transform.position_millimeters = [-200, 0, 1350];
        transform.basis_millionths = [[1_000_000, 0, 0], [0, 1_000_000, 0], [0, 0, 1_000_000]];
        objects.push(
            SceneObject::new(
                transform,
                MeshHandle::from_raw(card_mesh),
                MaterialHandle::from_raw(material_at),
            )
            .with_casts_shadow(false),
        );
    }
    objects
}

fn render(context: &GpuContext, members: Members, same_frame_capture: bool) -> Rendered {
    let scene = mixed_scene(members);
    let view = camera();
    let viewport = view.viewport();
    let mut frame = make_frame(context, &scene, [viewport.width, viewport.height]);
    let mut renderer = make_renderer(context, &scene);
    let mut target = OffscreenTarget::new(context.device(), viewport).unwrap();
    frame
        .prepare_receiver_gradients(context.device(), renderer.scene_mut(), 0.0)
        .unwrap();
    draw_frame(
        context,
        &view,
        &mut frame,
        &mut renderer,
        same_frame_capture,
    );
    let forward_depth = if members.declared && members.opaque && members.card {
        Some(assert_full_plan(&mut frame, &mut renderer))
    } else {
        None
    };
    Rendered {
        pixels: read_pixels(context, &frame, &mut target),
        forward_depth,
    }
}

fn make_frame(
    context: &GpuContext,
    scene: &RenderScene,
    size: [u32; 2],
) -> crate::compositor::FrameRenderer {
    crate::compositor::FrameRenderer::hdr(
        context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap()
}

pub(super) fn make_renderer(context: &GpuContext, scene: &RenderScene) -> ShadowedScene {
    let mut renderer = ShadowedScene::new(
        context,
        PreparedScene::new(scene).unwrap(),
        settings(),
        ShadowedTarget::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&colored_programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    renderer
        .set_depth_fitting(
            context,
            Some(crate::shadows::sdsm::SdsmSettings {
                policy: crate::shadows::sdsm::AdoptionPolicy::SameFrameCapture,
                range: super::sdsm::policy(),
            }),
        )
        .unwrap();
    renderer
}

fn draw_frame(
    context: &GpuContext,
    view: &SceneView,
    frame: &mut crate::compositor::FrameRenderer,
    renderer: &mut ShadowedScene,
    same_frame_capture: bool,
) {
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    renderer
        .render_depth_fitted_host(
            context,
            view,
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            crate::shadows::sdsm::HostFrame {
                source_frame: Some(0),
                same_frame_capture,
                terms: &[],
            },
            frame,
        )
        .unwrap();
}

fn assert_full_plan(
    frame: &mut crate::compositor::FrameRenderer,
    renderer: &mut ShadowedScene,
) -> DepthMode {
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let mode = frame.forward_depth(renderer.scene_mut(), &depth);
    assert_eq!(mode, DepthMode::Reuse);
    let passes = crate::compositor::plan_trace::take()
        .into_iter()
        .flat_map(|plan| plan.passes)
        .collect::<Vec<_>>();
    let opaque = passes
        .iter()
        .find(|pass| pass.starts_with("Opaque#"))
        .unwrap();
    let deferred = passes
        .iter()
        .find(|pass| pass.starts_with("DeferredLighting#"))
        .unwrap();
    assert!(
        opaque.contains("!ro"),
        "Opaque depth must be read-only: {opaque}"
    );
    assert!(
        !deferred.contains("!ro"),
        "DeferredLighting depth must be writable: {deferred}"
    );
    mode
}

fn read_pixels(
    context: &GpuContext,
    frame: &crate::compositor::FrameRenderer,
    target: &mut OffscreenTarget,
) -> Vec<u8> {
    let submitted = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            frame.encode_output(encoder, target.color_view()).unwrap();
            target.encode_readback(encoder).unwrap();
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
    target
        .read_encoded(context, submitted.submit().unwrap().index().unwrap())
        .unwrap()
        .pixels
}

fn counted_regions(
    full: &[u8],
    alone: &[u8],
    background: &[u8],
    no_opaque: &[u8],
    no_card: &[u8],
    lit: [u8; 4],
) -> [usize; 4] {
    let mut counts = [0; 4];
    for (index, pixel) in full.chunks_exact(4).enumerate() {
        let span = index * 4..index * 4 + 4;
        let equals = |other: &[u8]| pixel == &other[span.clone()];
        let alone_is_lit = alone[span.clone()] == lit;
        let declared_is_visible = alone[span.clone()] != background[span.clone()];
        let opaque_changes_declared = no_card[span.clone()] != alone[span.clone()];
        counts[0] += usize::from(equals(alone) && alone_is_lit && declared_is_visible);
        counts[1] += usize::from(equals(no_card) && opaque_changes_declared && declared_is_visible);
        counts[2] += usize::from(equals(no_opaque) && !equals(alone) && !equals(background));
        counts[3] += usize::from(
            no_opaque[span.clone()] != alone[span.clone()] && equals(no_card) && !equals(no_opaque),
        );
    }
    counts
}

fn projected_texel(view: &SceneView, point: Vec3) -> [usize; 2] {
    let ndc = view.view_projection_matrix().project_point3(point);
    let viewport = view.viewport();
    [
        projected_axis(ndc.x, viewport.width),
        projected_axis(-ndc.y, viewport.height),
    ]
}

fn projected_axis(ndc: f32, side: u32) -> usize {
    let side = u16::try_from(side).unwrap();
    let side_f32 = f32::from(side);
    let position = (ndc * 0.5 + 0.5) * side_f32;
    assert!((0.0..side_f32).contains(&position));
    usize::from(
        (0..side)
            .find(|&index| position < f32::from(index) + 1.0)
            .unwrap(),
    )
}

fn test_pixel(image: &[u8], width: u32, xy: [usize; 2]) -> [u8; 4] {
    let start = (xy[1] * width as usize + xy[0]) * 4;
    image[start..start + 4].try_into().unwrap()
}

fn assert_capture(context: &GpuContext, view: &SceneView, capture: bool) {
    let full = render(context, Members::FULL, capture);
    let alone = render(context, Members::ALONE, capture);
    let background = render(context, Members::BACKGROUND, capture);
    let no_opaque = render(context, Members::NO_OPAQUE, capture);
    let no_card = render(context, Members::NO_CARD, capture);
    assert_eq!(full.forward_depth, Some(DepthMode::Reuse));
    let lit_texel = projected_texel(view, Vec3::new(0.0, 0.0, 1.0));
    let lit = test_pixel(&alone.pixels, view.viewport().width, lit_texel);
    let background_at_lit = test_pixel(&background.pixels, view.viewport().width, lit_texel);
    assert_ne!(
        lit, background_at_lit,
        "declared surface must be visibly lit at world (0, 0, 1)"
    );
    let counts = counted_regions(
        &full.pixels,
        &alone.pixels,
        &background.pixels,
        &no_opaque.pixels,
        &no_card.pixels,
        lit,
    );
    print_counts(capture, counts);
    assert_counts(capture, counts);
}

fn print_counts(capture: bool, counts: [usize; 4]) {
    println!(
        "DEFERRED_DEPTH_PIXELS capture={capture} declared_lit={} opaque_in_front={} card_in_front={} card_rejected={}",
        counts[0], counts[1], counts[2], counts[3]
    );
}

fn assert_counts(capture: bool, counts: [usize; 4]) {
    assert!(
        counts[0] > 0,
        "capture={capture} declared_lit count is zero"
    );
    assert!(
        counts[1] > 0,
        "capture={capture} opaque_in_front count is zero"
    );
    assert!(
        counts[2] > 0,
        "capture={capture} card_in_front count is zero"
    );
    assert!(
        counts[3] > 0,
        "capture={capture} card_rejected count is zero"
    );
}

#[test]
fn deferred_lighting_pixels_survive_reused_relief_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let view = camera();
    for capture in [false, true] {
        assert_capture(&context, &view, capture);
    }
}
