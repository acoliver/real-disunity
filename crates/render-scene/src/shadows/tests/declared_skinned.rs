//! End-to-end acceptance for packed declared skin streams in camera and caster passes.
use self::fixture::{mesh, object, pose, programs, rigid_only_programs, scene};
use self::regions::{Region, count as region_count, quad as projected_quad, same_region};
use super::refresh::depth_layers;
use super::*;
use crate::CameraPose;
use crate::draw::PreparedReplacements;
use worldrunner_render_plan::{
    SceneAffineMatrix, SceneReplacements, SceneSkinInfluence, SceneSkinPose, SkeletonHandle,
    SkinPoseHandle,
};

mod borrowed;
mod fixture;
mod regions;

fn draw(context: &GpuContext, renderer: &mut ShadowedScene) -> (Vec<[u8; 4]>, Vec<Vec<f32>>) {
    draw_at(context, renderer, &super::fixture::view())
}

fn draw_at(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    scene_view: &SceneView,
) -> (Vec<[u8; 4]>, Vec<Vec<f32>>) {
    let target = OffscreenTarget::new(context.device(), scene_view.viewport())
        .expect("offscreen target allocates");
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, scene_view, &target)
        .expect("camera and shadow frame draws");
    let pixels = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .map_or_else(Vec::new, |texture| {
            super::deferred_gbuffer::read_rgba8(context, &texture)
        });
    (pixels, depth_layers(context, renderer))
}

fn stock_mesh() -> SceneMesh {
    let mut vertices = Vec::new();
    let mut influences = Vec::new();
    for (index, [x, y]) in [
        [-1_000, -500],
        [-500, -500],
        [-500, 500],
        [-1_000, 500],
        [-400, -500],
        [0, -500],
        [0, 500],
        [-400, 500],
        [100, -500],
        [600, -500],
        [600, 500],
        [100, 500],
    ]
    .into_iter()
    .enumerate()
    {
        vertices.push(SceneVertex {
            tangent_micro: None,
            position_millimeters: [x, y, 0],
            normal_micro: [0, 0, 1_000_000],
            texcoord_micro: [0, 0],
        });
        influences.push(SceneSkinInfluence {
            joints: [u8::from(index >= 4), 0, 0, 0],
            weights: [if (4..8).contains(&index) { 0 } else { 255 }, 0, 0, 0],
        });
    }
    let indices = (0..3_u32)
        .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|index| quad * 4 + index))
        .collect();
    let lod = SceneMeshLod::new(0, vertices, indices, None)
        .expect("stock ribbon vertices validate")
        .with_skin_influences(SkeletonHandle::from_raw(0), influences)
        .expect("stock influences validate");
    SceneMesh::new(vec![lod]).expect("stock ribbon validates")
}

fn stock_scene(pose_value: SceneSkinPose) -> RenderScene {
    let template = fixture::scene(vec![pose(0)], vec![]);
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![stock_mesh()],
        vec![fixture::object([0, 0, 1_000], 0)],
        template.geometry().skeletons().to_vec(),
        vec![pose_value],
    )
    .expect("stock skinned scene validates");
    RenderScene::new(SceneParts {
        resources: template.resources().clone(),
        geometry,
        terrain: None,
        effects: template.effects().cloned(),
    })
    .expect("stock scene validates")
}

fn stock_frame(context: &GpuContext, source: &RenderScene) -> (Vec<[u8; 4]>, Vec<Vec<f32>>) {
    let mut renderer = shadowed(context, source, super::fixture::settings())
        .expect("stock skinned renderer prepares");
    renderer
        .scene_mut()
        .set_deferred_route(Some(super::deferred_gbuffer::route()));
    draw(context, &mut renderer)
}

fn coverage(pixels: &[[u8; 4]]) -> usize {
    pixels.iter().filter(|pixel| **pixel != [0; 4]).count()
}

fn depth_coverage(layers: &[Vec<f32>]) -> usize {
    layers
        .iter()
        .flatten()
        .filter(|&&depth| depth < 1.0)
        .count()
}

fn largest_depth_difference(a: &[Vec<f32>], b: &[Vec<f32>]) -> f32 {
    assert_eq!(
        a.len(),
        b.len(),
        "reference and candidate have the same cascade count"
    );
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

fn rigid_reference(context: &GpuContext, shift: i64) -> Vec<[u8; 4]> {
    let source = fixture::posed_rigid_scene(shift);
    let mut renderer = shadowed(context, &source, super::fixture::settings())
        .expect("CPU-posed rigid reference renderer prepares");
    renderer
        .scene_mut()
        .set_game_material_programs(&rigid_only_programs())
        .expect("rigid packed reference program registers");
    renderer
        .scene_mut()
        .set_deferred_route(Some(super::deferred_gbuffer::route()));
    draw(context, &mut renderer).0
}

fn mask(pixels: &[[u8; 4]]) -> Vec<bool> {
    pixels.iter().map(|pixel| *pixel != [0; 4]).collect()
}

fn packed_renderer(context: &GpuContext, source: &RenderScene) -> ShadowedScene {
    let mut renderer = shadowed(context, source, super::fixture::settings())
        .expect("packed skinned renderer prepares");
    renderer
        .scene_mut()
        .set_game_material_programs(&programs())
        .expect("packed skin palette import resolves");
    renderer
        .scene_mut()
        .set_deferred_route(Some(super::deferred_gbuffer::route()));
    renderer
}

#[test]
fn packed_skinned_caster_matches_stock_direct_and_indirect() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    let stock = stock_frame(&context, &stock_scene(pose(400)));
    let packed_source = scene(vec![pose(400)], vec![object([0, 0, 1_000], 0)]);
    let mut direct = packed_renderer(&context, &packed_source);
    direct.scene_mut().set_indirect_draws_for_test(false);
    let (_, direct_depth) = draw(&context, &mut direct);
    let mut indirect = packed_renderer(&context, &packed_source);
    indirect.scene_mut().set_indirect_draws_for_test(false);
    indirect.scene_mut().set_indirect_draws_for_test(true);
    let (_, indirect_depth) = draw(&context, &mut indirect);
    assert!(
        depth_coverage(&stock.1) > 0,
        "stock skinned reference shadow depth has coverage"
    );
    assert!(
        depth_coverage(&direct_depth) > 0,
        "packed direct skinned caster writes shadow depth"
    );
    assert!(
        depth_coverage(&indirect_depth) > 0,
        "packed indirect skinned caster writes shadow depth"
    );
    assert!(
        largest_depth_difference(&stock.1, &direct_depth) < 1e-4,
        "packed direct skinned depth matches stock skinning"
    );
    assert!(
        largest_depth_difference(&stock.1, &indirect_depth) < 1e-4,
        "packed indirect skinned depth matches stock skinning"
    );
}

#[test]
fn packed_skinned_camera_draw_matches_posed_reference_and_updates_pose() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    let packed_source = scene(vec![pose(0)], vec![object([0, 0, 1_000], 0)]);
    let mut resident = packed_renderer(&context, &packed_source);
    let (bind_pixels, _bind_depth) = draw(&context, &mut resident);
    let bind_reference = rigid_reference(&context, 0);
    let bent_reference = rigid_reference(&context, 600);
    let stock_bent = stock_frame(&context, &stock_scene(pose(600)));
    let bind_mask = mask(&bind_reference);
    let bent_mask = mask(&bent_reference);
    assert!(
        coverage(&bind_reference) > 16,
        "CPU-posed rigid bind reference has camera coverage"
    );
    assert!(
        coverage(&bent_reference) > 16,
        "CPU-posed rigid bent reference has camera coverage"
    );
    assert_ne!(
        bind_mask, bent_mask,
        "CPU-posed rigid reference masks differ between poses"
    );
    assert_eq!(
        mask(&bind_pixels),
        bind_mask,
        "packed skinned bind camera mask matches the rigid reference pixel by pixel"
    );
    assert!(
        depth_coverage(&stock_bent.1) > 0,
        "stock bent skinned reference has shadow depth coverage"
    );
    let walked = pose(600);
    resident
        .scene_mut()
        .write_skin_poses(&[(SkinPoseHandle::from_raw(0), &walked)]);
    let (after_pixels, after_depth) = draw(&context, &mut resident);
    assert_eq!(
        mask(&after_pixels),
        bent_mask,
        "resident packed bent camera mask matches the CPU-posed rigid reference pixel by pixel"
    );
    assert!(
        largest_depth_difference(&stock_bent.1, &after_depth) < 1e-4,
        "resident bent shadow depth matches the stock skinned reference"
    );
}

/// The screen regions of a placement's three quads when joint 1 moves the third by `shift`.
fn placement_regions(view: &SceneView, x: i64, shift: i64) -> [Region; 3] {
    [
        projected_quad(view, [x - 1_000, x - 500]),
        projected_quad(view, [x - 400, x]),
        projected_quad(view, [x + 100 + shift, x + 600 + shift]),
    ]
}

#[test]
fn packed_skinned_batch_uses_per_instance_poses_and_compacts() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    // Each moved quad lands at least 0.1 m from every quad of the bind pose.
    let placed = [(-3_000_i64, 1_300_i64), (0, 0), (3_000, -1_700)];
    let objects = placed
        .into_iter()
        .zip(0_u32..)
        .map(|((x, _), index)| object([x, 0, 1_000], index))
        .collect::<Vec<_>>();
    let source = scene(placed.map(|(_, shift)| pose(shift)).to_vec(), objects);
    let mut renderer = packed_renderer(&context, &source);
    renderer.scene_mut().set_indirect_draws_for_test(true);
    let view = super::fixture::view();
    let width = usize::try_from(view.viewport().width).expect("viewport width fits usize");
    let (pixels, _) = draw(&context, &mut renderer);
    let regions = placed.map(|(x, shift)| placement_regions(&view, x, shift));
    for region in regions.into_iter().flatten() {
        assert!(
            region_count(&pixels, width, region) > 4,
            "every quad is drawn where its own placement's pose puts it: {region:?}"
        );
    }
    for (x, _) in [placed[0], placed[2]] {
        let [_, _, bind] = placement_regions(&view, x, 0);
        assert_eq!(
            region_count(&pixels, width, bind),
            0,
            "the moved quad of the placement at {x} mm leaves its bind position"
        );
    }
    let hidden = renderer
        .scene_mut()
        .instance_handles()
        .nth(1)
        .expect("middle placement is resident");
    renderer
        .scene_mut()
        .set_instance_visible(hidden, false)
        .expect("middle placement hides");
    let (compacted, _) = draw(&context, &mut renderer);
    for region in regions[1] {
        let left = region_count(&compacted, width, region);
        assert_eq!(left, 0, "hiding the middle placement empties {region:?}");
    }
    for region in regions[0].into_iter().chain(regions[2]) {
        assert!(
            same_region(&pixels, &compacted, width, region),
            "compaction keeps the other placements and their poses: {region:?}"
        );
    }
}

#[test]
fn packed_skinned_shared_views_keep_single_mesh_census_copy() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    let source = scene(vec![pose(300)], vec![object([0, 0, 1_000], 0)]);
    let before = context
        .submission()
        .census()
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::Mesh);
    let expected = 12_u64 * 20 + 18 * 4;
    let mut renderer = packed_renderer(&context, &source);
    let prepared = context
        .submission()
        .census()
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::Mesh);
    assert_eq!(
        prepared - before,
        expected,
        "one resident packed vertex and index copy is counted"
    );
    let (pixels, layers) = draw(&context, &mut renderer);
    assert!(
        coverage(&pixels) > 16,
        "packed camera view draws the skinned mesh"
    );
    assert!(
        depth_coverage(&layers) > 0,
        "packed shadow view draws the skinned mesh"
    );
    assert_eq!(
        context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Mesh),
        prepared,
        "camera and shadow views do not duplicate resident mesh storage"
    );
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    borrowed::install(&mut renderer, &mut scheduler, &context);
    let view = super::fixture::view();
    let borrowed = borrowed::read(&context, &mut renderer, &mut scheduler, &view);
    assert!(
        coverage(&borrowed) > 16,
        "a game pass draws the borrowed skinned mesh"
    );
    assert_eq!(
        context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Mesh),
        prepared,
        "a borrowing game pass does not duplicate resident mesh storage"
    );
}

/// The camera, shadow and borrowed views of one resident packed mesh.
#[derive(PartialEq)]
struct Views {
    camera: Vec<[u8; 4]>,
    shadow: Vec<Vec<f32>>,
    borrowed: Vec<[u8; 4]>,
}

impl Views {
    fn draw(
        context: &GpuContext,
        renderer: &mut ShadowedScene,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Self {
        let (camera, shadow) = draw(context, renderer);
        let view = super::fixture::view();
        let borrowed = borrowed::read(context, renderer, scheduler, &view);
        assert!(coverage(&camera) > 16, "the camera view has coverage");
        assert!(depth_coverage(&shadow) > 0, "the shadow view has coverage");
        assert!(coverage(&borrowed) > 16, "the borrowed view has coverage");
        Self {
            camera,
            shadow,
            borrowed,
        }
    }
}

#[test]
fn packed_skinned_replace_mesh_updates_all_views_and_drop_is_noop() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    let source = scene(vec![pose(0)], vec![object([0, 0, 1_000], 0)]);
    let mut renderer = packed_renderer(&context, &source);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    borrowed::install(&mut renderer, &mut scheduler, &context);
    let original = Views::draw(&context, &mut renderer, &mut scheduler);
    let replacements = SceneReplacements {
        textures: Vec::new(),
        meshes: vec![(MeshHandle::from_raw(0), mesh(0, 1.0, true))],
    };
    let prepare = || {
        PreparedReplacements::new(&source, &replacements).expect("replacement packed mesh prepares")
    };
    drop(prepare());
    assert!(
        Views::draw(&context, &mut renderer, &mut scheduler) == original,
        "a dropped replacement leaves every view unchanged"
    );
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    gpu.replace_resources_prepared(
        context.device(),
        context.submission(),
        pipelines,
        &prepare(),
    )
    .expect("replacement updates the resident mesh");
    let updated = Views::draw(&context, &mut renderer, &mut scheduler);
    assert!(
        updated.camera != original.camera,
        "an applied replacement changes the camera view"
    );
    assert!(
        updated.shadow != original.shadow,
        "an applied replacement changes the shadow view"
    );
    assert!(
        updated.borrowed != original.borrowed,
        "an applied replacement changes the borrowed view"
    );
}

fn mixed_scene() -> RenderScene {
    let skinned = mesh(0, 0.0, true).lods()[0].clone();
    let rigid_source = mesh(1, 0.8, false);
    let rigid_source = &rigid_source.lods()[0];
    let rigid = SceneMeshLod::declared(
        1,
        rigid_source
            .declared_vertices()
            .expect("rigid packed bytes exist")
            .clone(),
        rigid_source.indices().to_vec().into(),
        rigid_source.bounds_millimeters(),
    );
    let combined = SceneMesh::with_distances(vec![skinned, rigid], vec![10_000, 40_000])
        .expect("mixed LOD chain validates");
    let template = scene(vec![pose(300)], vec![object([0, 0, 1_000], 0)]);
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![combined],
        template.geometry().objects().to_vec(),
        template.geometry().skeletons().to_vec(),
        vec![pose(300)],
    )
    .expect("mixed skinned geometry validates")
    .with_declared_formats(vec![fixture::format(true), fixture::format(false)])
    .expect("both packed formats validate");
    RenderScene::new(SceneParts {
        resources: template.resources().clone(),
        geometry,
        terrain: None,
        effects: template.effects().cloned(),
    })
    .expect("mixed LOD scene validates")
}

fn lod_view(eye_y: i64) -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: [0, eye_y, 6_500],
            target_millimeters: [0, 0, 0],
        },
        *super::fixture::effects(600_000).camera(),
        super::fixture::view().viewport(),
    )
    .expect("LOD camera validates")
}

#[test]
fn mixed_skinned_near_and_rigid_far_packed_lods_draw_both() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::context();
    let source = mixed_scene();
    let mut renderer = shadowed(&context, &source, super::fixture::settings())
        .expect("mixed packed LOD renderer prepares");
    renderer
        .scene_mut()
        .set_game_material_programs(&fixture::programs_with_rigid())
        .expect("skinned and rigid LOD programs register");
    renderer
        .scene_mut()
        .set_deferred_route(Some(super::deferred_gbuffer::route()));
    let (near, _) = draw_at(&context, &mut renderer, &lod_view(-4_000));
    assert!(coverage(&near) > 16, "near packed skinned LOD draws pixels");
    assert!(
        near.contains(&[204, 51, 51, 255]),
        "near camera selects skinned format"
    );
    assert!(
        !near.contains(&[51, 204, 51, 255]),
        "near image excludes rigid colour"
    );
    let (far, _) = draw_at(&context, &mut renderer, &lod_view(-16_000));
    assert!(coverage(&far) > 16, "far packed rigid LOD draws pixels");
    assert!(
        far.contains(&[51, 204, 51, 255]),
        "far camera selects rigid format"
    );
    assert!(
        !far.contains(&[204, 51, 51, 255]),
        "far image excludes skinned colour"
    );
}

#[test]
fn packed_skinned_short_pose_and_unknown_skeleton_are_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let short = SceneSkinPose::rest_pose(1).expect("short pose itself is valid");
    let short_geometry = SceneGeometry::new_with_skinning_resources(
        vec![mesh(0, 0.0, true)],
        vec![object([0, 0, 1_000], 0)],
        vec![fixture_skeleton()],
        vec![short],
    );
    assert!(
        matches!(
            short_geometry,
            Err(SceneValidationError::SkinPoseJointCountMismatch {
                pose_joints: 1,
                skeleton_joints: 2
            })
        ),
        "packed skinned geometry refuses a pose shorter than its skeleton"
    );
    let outside = mesh(0, 0.0, true).lods()[0]
        .clone()
        .with_skin_declaration(SkeletonHandle::from_raw(1), 2)
        .expect("level declaration is structurally valid");
    let unknown = SceneGeometry::new_with_skinning_resources(
        vec![SceneMesh::new(vec![outside]).expect("unknown-skeleton mesh is structurally valid")],
        vec![],
        vec![fixture_skeleton()],
        vec![],
    );
    assert!(
        matches!(
            unknown,
            Err(SceneValidationError::HandleOutOfRange {
                resource: "skeleton",
                handle: 1,
                ..
            })
        ),
        "packed skinned geometry refuses an unknown skeleton index"
    );
}

fn fixture_skeleton() -> SceneSkeleton {
    SceneSkeleton::new(vec![None, Some(0)], vec![SceneAffineMatrix::IDENTITY; 2])
        .expect("two-joint skeleton validates")
}
