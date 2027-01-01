use super::contribution::{UiRenderPlan, extract_ui_layout_in};
use super::presentation::UiPresentation;
use super::*;
use crate::graphics::{MaterialEdit, ShaderSource, WorldShader};
use crate::presentation::Camera;
use crate::presentation::extraction::ScreenCamera;
use crate::presentation::extraction::{WorldRenderPlan, append_ui_from, extract_world};
use crate::{
    ComponentDesc, ComponentHandle, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use crate::ui_font;

const SIZE: [u32; 2] = [640, 480];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Work {
    Roots,
    Topology,
    Groups,
    Layout,
    Rows,
    Arena,
    Projection,
    RowComponent,
}

thread_local! {
    static WORK: RefCell<BTreeMap<(Work, Option<ObjectHandle>), usize>> = const { RefCell::new(BTreeMap::new()) };
}

pub(super) fn count(kind: Work, root: Option<ObjectHandle>) {
    WORK.with_borrow_mut(|work| *work.entry((kind, root)).or_default() += 1);
}

fn counts() -> BTreeMap<(Work, Option<ObjectHandle>), usize> {
    WORK.with_borrow_mut(std::mem::take)
}

#[path = "extraction_rect_tests.rs"]
mod rect_tests;

fn full(
    world: &World,
    fonts: &FontBook,
    size: [u32; 2],
) -> Result<(UiRenderPlan, Vec<UiGraphic>), WorldError> {
    let layout = world.ui_layout(size.into(), &UiLayoutRules::default())?;
    extract_ui_layout_in(&ScreenCamera::new(world), fonts, layout)
}

fn prepare(
    world: &mut World,
    fonts: &FontBook,
    size: [u32; 2],
) -> Result<Arc<PreparedUi>, WorldError> {
    world.with_ui_orders(|world, orders| {
        let screen = ScreenCamera::new(world);
        orders.prepare(
            world,
            None,
            fonts,
            size,
            screen.selected()?.map(|selected| selected.camera),
        )
    })
}

fn legacy(
    mut frame: WorldRenderPlan,
    plan: &UiRenderPlan,
    graphics: &[UiGraphic],
) -> WorldRenderPlan {
    append_graphics(&mut frame, graphics).unwrap();
    append_ui_from(&mut frame, plan, 100).unwrap();
    frame
}

fn equal(f: &mut Fixture, size: [u32; 2]) {
    let actual = prepare(&mut f.world, &f.fonts, size);
    let expected = full(&f.world, &f.fonts, size);
    match (actual, expected) {
        (Ok(actual), Ok((plan, graphics))) => {
            let expected_presentation = UiPresentation::from_plan(&plan);
            assert_eq!(
                actual.presentation.draws.len(),
                expected_presentation.draws.len()
            );
            for (index, (actual, expected)) in actual
                .presentation
                .draws
                .iter()
                .zip(&expected_presentation.draws)
                .enumerate()
            {
                assert_eq!(actual, expected, "presentation draw {index}");
            }
            let frame = extract_world(&f.world, size).unwrap();
            assert_eq!(
                legacy(frame.clone(), &actual.plan, &actual.graphics),
                legacy(frame, &plan, &graphics)
            );
        }
        (Err(actual), Err(expected)) => assert_eq!(actual.to_string(), expected.to_string()),
        (actual, expected) => panic!("different prepare results: {actual:?}, {expected:?}"),
    }
    for &renderer in &f.renderers {
        assert_eq!(
            f.world.canvas_renderer_depths(renderer),
            f.world.uncached_canvas_renderer_depths(renderer)
        );
    }
}

fn rect() -> RectTransform {
    RectTransform {
        size_delta: glam::Vec2::splat(96.),
        ..Default::default()
    }
}

fn object(world: &mut World, parent: Option<ObjectHandle>) -> (ObjectHandle, ComponentHandle) {
    let node = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(node, parent, ParentSpace::KeepLocal)
        .unwrap();
    let rect = world
        .add_component(node, ComponentDesc::RectTransform(rect()))
        .unwrap();
    (node, rect)
}

fn canvas(world: &mut World, object: ObjectHandle) -> ComponentHandle {
    world
        .add_component(object, ComponentDesc::Canvas(overlay()))
        .unwrap()
}

fn overlay() -> Canvas {
    Canvas {
        mode: CanvasMode::ScreenSpaceOverlay,
        ..Default::default()
    }
}

fn mesh(triangle: bool) -> Arc<UiGeometry> {
    let vertices = [
        (-30., -30., 0., 0.),
        (-30., 30., 0., 1.),
        (30., 30., 1., 1.),
        (30., -30., 1., 0.),
    ]
    .map(|(x, y, u, v)| UiVertex {
        position: [x, y, 0.],
        uv: [u, v],
        color: [0.9, 0.8, 0.7, 0.6],
        normal: [0.; 3],
        extra_uv: UiExtraUv::default(),
    });
    let indices = if triangle {
        vec![0, 1, 2, 2, 3, 0, 0, 2, 3]
    } else {
        vec![0, 1, 2, 2, 3, 0]
    };
    Arc::new(UiGeometry::new(vertices.into(), indices).unwrap())
}

fn renderer(geometry: Arc<UiGeometry>) -> CanvasRenderer {
    CanvasRenderer {
        geometry: Some(geometry),
        clip_rect: Some([-17.7, -14.2, 41.8, 43.9]),
        ..Default::default()
    }
}

struct Fixture {
    world: World,
    fonts: FontBook,
    font: FontId,
    camera: ComponentHandle,
    outer: ObjectHandle,
    roots: [ObjectHandle; 3],
    branches: [ObjectHandle; 2],
    leaf: ObjectHandle,
    rect: ComponentHandle,
    group: ComponentHandle,
    text: ComponentHandle,
    canvases: Vec<ComponentHandle>,
    renderers: Vec<ComponentHandle>,
}

fn fixture() -> Fixture {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let outer = object(&mut world, None).0;
    world
        .add_component(
            outer,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.37,
                ..Default::default()
            }),
        )
        .unwrap();
    let roots = [Some(outer), None, None].map(|parent| object(&mut world, parent).0);
    let mut canvases: Vec<_> = roots.map(|root| canvas(&mut world, root)).into();
    let branches = [(); 2].map(|()| object(&mut world, Some(roots[0])).0);
    canvases.push(canvas(&mut world, branches[1]));
    let (leaf, rect) = object(&mut world, Some(branches[0]));
    let group = world
        .add_component(leaf, ComponentDesc::CanvasGroup(CanvasGroup::default()))
        .unwrap();
    let mut text = TextRun::new(font);
    text.text = "AAA".into();
    text.color = [0.4, 0.5, 0.6, 0.7];
    let text = world
        .add_component(leaf, ComponentDesc::Text(text))
        .unwrap();
    let renderers = [leaf, branches[1], roots[1], roots[2]]
        .map(|node| {
            world
                .add_component(
                    node,
                    ComponentDesc::CanvasRenderer(renderer(mesh(node == leaf))),
                )
                .unwrap()
        })
        .into();
    Fixture {
        world,
        fonts,
        font,
        camera,
        outer,
        roots,
        branches,
        leaf,
        rect,
        group,
        text,
        canvases,
        renderers,
    }
}

#[test]
fn retained_outputs_match_full_walk_after_edits() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let initial = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert!(!initial.presentation.coverage.is_empty());
    assert!(!initial.graphics[0].quads.is_empty());
    assert!(initial.graphics.iter().any(|g| !g.triangles.is_empty()));
    let mut revised_text = TextRun::new(f.font);
    revised_text.text = "BBB".into();
    revised_text.color = [0.4, 0.5, 0.6, 0.7];
    f.world
        .set_component(f.text, ComponentDesc::Text(revised_text))
        .unwrap();
    equal(&mut f, SIZE);
    for parent in [f.branches[1], f.roots[1], f.branches[0]] {
        f.world
            .set_parent(f.leaf, Some(parent), ParentSpace::KeepLocal)
            .unwrap();
        equal(&mut f, SIZE);
    }
    for active in [false, true] {
        f.world.set_active(f.roots[0], active).unwrap();
        equal(&mut f, SIZE);
    }
    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(Canvas {
                sorting_order: 4,
                ..overlay()
            }),
        )
        .unwrap();
    equal(&mut f, SIZE);
    f.world
        .set_component(
            f.canvases[3],
            ComponentDesc::Canvas(Canvas {
                sorting_layer: 2,
                override_sorting: true,
                ..overlay()
            }),
        )
        .unwrap();
    equal(&mut f, SIZE);
    for (alpha, blocks_raycasts, ignore_parent_groups) in [
        (0.77, true, false),
        (0.77, false, false),
        (0.77, false, true),
        (0., false, true),
    ] {
        f.world
            .set_component(
                f.group,
                ComponentDesc::CanvasGroup(CanvasGroup {
                    alpha,
                    flags: CanvasGroupFlags {
                        blocks_raycasts,
                        ignore_parent_groups,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            )
            .unwrap();
        equal(&mut f, SIZE);
    }
    f.world.remove_component(f.group).unwrap();
    equal(&mut f, SIZE);
    resize(&mut f.world, f.rect, 62.);
    equal(&mut f, SIZE);
    let extra = edit_renderers(&mut f);
    publication_and_material(&mut f, extra);
    equal(&mut f, [800, 600]);
    equal(&mut f, [0, 480]);
    f.world
        .set_parent(f.leaf, None, ParentSpace::KeepLocal)
        .unwrap();
    equal(&mut f, SIZE);
    assert_eq!(
        prepare(&mut f.world, &f.fonts, SIZE)
            .unwrap_err()
            .to_string(),
        WorldError::from(UiError::MissingLayout).to_string()
    );
    f.world
        .set_parent(f.leaf, Some(f.roots[0]), ParentSpace::KeepLocal)
        .unwrap();
    equal(&mut f, SIZE);
}

fn edit_renderers(f: &mut Fixture) -> ComponentHandle {
    let original = f.renderers[0];
    f.world
        .set_component(
            original,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                color: [0.1, 0.2, 0.3, 0.4],
                clip_rect: None,
                ..renderer(mesh(true))
            }),
        )
        .unwrap();
    equal(f, SIZE);
    f.world.destroy_component(original).unwrap();
    equal(f, SIZE);
    let extra = f
        .world
        .add_component(f.leaf, ComponentDesc::CanvasRenderer(renderer(mesh(false))))
        .unwrap();
    f.renderers.push(extra);
    equal(f, SIZE);
    f.world.remove_component(original).unwrap();
    equal(f, SIZE);
    extra
}

fn publication_and_material(f: &mut Fixture, extra: ComponentHandle) {
    let batch = f.world.begin_construction().unwrap();
    let node = f
        .world
        .create_object_in(batch, ObjectDesc::default())
        .unwrap();
    f.world
        .set_parent(node, Some(f.roots[1]), ParentSpace::KeepLocal)
        .unwrap();
    f.world
        .add_component(node, ComponentDesc::RectTransform(rect()))
        .unwrap();
    f.renderers.push(
        f.world
            .add_component(node, ComponentDesc::CanvasRenderer(renderer(mesh(false))))
            .unwrap(),
    );
    equal(f, SIZE);
    f.world.publish_construction(batch).unwrap();
    equal(f, SIZE);
    f.world
        .destroy(node, crate::DestroyWhen::EndOfFrame)
        .unwrap();
    equal(f, SIZE);
    f.world.destroy_object(node).unwrap();
    equal(f, SIZE);
    let shader = f
        .world
        .create_shader(WorldShader {
            name: "Game/Ink".into(),
            source: Some(ShaderSource {
                file: "fixture".into(),
                path_id: 1,
            }),
        })
        .unwrap();
    let material = f.world.create_material(shader).unwrap();
    f.world
        .set_component(
            extra,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                world_material: Some(material),
                ..renderer(mesh(false))
            }),
        )
        .unwrap();
    equal(f, SIZE);
    f.world
        .update_shader(
            shader,
            WorldShader {
                name: "Game/Ink Revised".into(),
                source: None,
            },
        )
        .unwrap();
    equal(f, SIZE);
    f.world
        .edit_material(material, MaterialEdit::RenderQueue(123))
        .unwrap();
    equal(f, SIZE);
    f.world.destroy_material(material).unwrap();
    equal(f, SIZE);
    let replacement = f.world.create_material(shader).unwrap();
    assert_ne!(material, replacement);
    equal(f, SIZE);
}

fn resize(world: &mut World, rect_handle: ComponentHandle, width: f32) {
    let mut value = rect();
    value.size_delta.x = width;
    world
        .set_component(rect_handle, ComponentDesc::RectTransform(value))
        .unwrap();
}

#[test]
fn warm_prepares_do_no_extraction_work() {
    let mut f = fixture();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert!(counts().is_empty(), "unchanged prepare rebuilt UI");
    let unrelated = f.world.create_object(ObjectDesc::default()).unwrap();
    f.world.set_active(unrelated, false).unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert!(counts().is_empty(), "unrelated edits rebuilt UI");
}

#[test]
fn resize_confines_work_to_its_canvas_without_building_topology_or_groups() {
    let mut f = fixture();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    resize(&mut f.world, f.rect, 75.);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    assert_eq!(touched(&work), [Some(f.roots[0])].into());
    assert!(work.keys().any(|(kind, _)| *kind == Work::Layout));
    assert!(
        !work
            .keys()
            .any(|(kind, _)| matches!(kind, Work::Groups | Work::Topology | Work::Roots))
    );
}

#[test]
fn cross_root_move_shares_click_topology_and_touches_both_canvases_only() {
    let mut f = fixture();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    f.world
        .set_parent(f.leaf, Some(f.roots[1]), ParentSpace::KeepLocal)
        .unwrap();
    let renderer = f.renderers[0];
    let before = f.world.canvas_renderer_depths(renderer).unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert_eq!(f.world.canvas_renderer_depths(renderer).unwrap(), before);
    let work = counts();
    assert_eq!(touched(&work), [Some(f.roots[0]), Some(f.roots[1])].into());
    for root in [f.roots[0], f.roots[1]] {
        assert_eq!(work.get(&(Work::Topology, Some(root))), Some(&1));
    }
}

fn touched(work: &BTreeMap<(Work, Option<ObjectHandle>), usize>) -> BTreeSet<Option<ObjectHandle>> {
    work.keys().map(|(_, root)| *root).collect()
}

fn timing_tree() -> (World, ComponentHandle) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let quad = mesh(false);
    let mut changed = None;
    for _ in 0..32 {
        let (root, _) = object(&mut world, None);
        canvas(&mut world, root);
        let mut parent = root;
        for i in 1..256 {
            let (node, rect) = object(&mut world, Some(parent));
            world
                .add_component(node, ComponentDesc::CanvasRenderer(renderer(quad.clone())))
                .unwrap();
            if i % 16 == 1 {
                parent = node;
                world
                    .add_component(
                        node,
                        ComponentDesc::CanvasGroup(CanvasGroup {
                            alpha: 0.95,
                            ..Default::default()
                        }),
                    )
                    .unwrap();
            } else if i % 16 == 0 {
                parent = root;
            }
            changed.get_or_insert(rect);
        }
    }
    (world, changed.unwrap())
}

fn measure(name: &str, mut sample: impl FnMut(usize) -> f64) {
    for i in 0..16 {
        sample(i);
    }
    let mut times: Vec<_> = (0..1000).map(sample).collect();
    times.sort_by(f64::total_cmp);
    println!(
        "{name}: n={} median={:.2} us p95={:.2} us",
        times.len(),
        f64::midpoint(times[499], times[500]),
        times[949]
    );
}

#[test]
#[ignore = "release-only extraction timing"]
fn extraction_timing() {
    let (mut world, changed) = timing_tree();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    measure("full extraction", |_| {
        let start = Instant::now();
        let (plan, graphics) = full(&world, &fonts, SIZE).unwrap();
        std::hint::black_box((UiPresentation::from_plan(&plan), plan, graphics));
        start.elapsed().as_secs_f64() * 1e6
    });
    for (name, edit) in [("retained no change", false), ("retained one canvas", true)] {
        measure(name, |i| {
            if edit {
                resize(&mut world, changed, if i % 2 == 0 { 75. } else { 76. });
            }
            let start = Instant::now();
            std::hint::black_box(
                world
                    .with_ui_orders(|world, orders| orders.prepare(world, None, &fonts, SIZE, None))
                    .unwrap(),
            );
            start.elapsed().as_secs_f64() * 1e6
        });
    }
    let snapshot = prepare(&mut world, &fonts, SIZE).unwrap();
    measure("owned output copy", |_| {
        let start = Instant::now();
        std::hint::black_box((
            (*snapshot.presentation).clone(),
            snapshot.plan.clone(),
            snapshot.graphics.clone(),
        ));
        start.elapsed().as_secs_f64() * 1e6
    });
}

#[test]
fn pending_canvas_replacement_preserves_published_slot_rank() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    f.world.destroy_component(f.canvases[0]).unwrap();
    equal(&mut f, SIZE);
    let replacement = canvas(&mut f.world, f.roots[0]);
    f.canvases.push(replacement);
    equal(&mut f, SIZE);
    f.world.remove_component(f.canvases[0]).unwrap();
    equal(&mut f, SIZE);
}

#[test]
fn full_resync_rebuilds_every_partition_and_matches_full_extraction() {
    let mut f = fixture();
    let unrelated = f.world.create_object(ObjectDesc::default()).unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    for index in 1..=4097 {
        f.world
            .set_layer(unrelated, u8::from(index % 2 != 0))
            .unwrap();
    }
    let actual = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    let (expected_plan, expected_graphics) = full(&f.world, &f.fonts, SIZE).unwrap();
    assert_eq!(
        *actual.presentation,
        UiPresentation::from_plan(&expected_plan)
    );
    let frame = extract_world(&f.world, SIZE).unwrap();
    assert_eq!(
        legacy(frame.clone(), &actual.plan, &actual.graphics),
        legacy(frame, &expected_plan, &expected_graphics)
    );
    assert_eq!(
        touched(&work),
        [
            Some(f.outer),
            Some(f.roots[0]),
            Some(f.roots[1]),
            Some(f.roots[2]),
        ]
        .into()
    );
}

#[test]
fn retained_live_camera_canvas_tracks_camera_size_and_reuses_unchanged_output() {
    let mut f = fixture();
    let camera = f.camera;
    f.world
        .set_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 5.,
                ..Camera::default()
            }),
        )
        .unwrap();
    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceCamera {
                    camera,
                    orthographic_size: 5.,
                    plane_distance: 2.,
                },
                ..overlay()
            }),
        )
        .unwrap();

    let explicit = camera_canvas_draw(&mut f, camera, SIZE);
    assert_eq!(
        explicit[0].canvas_camera.unwrap().world_per_pixel.to_bits(),
        (10_f32 / 480.).to_bits()
    );
    f.world
        .set_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 7.,
                ..Camera::default()
            }),
        )
        .unwrap();
    assert_eq!(explicit, camera_canvas_draw(&mut f, camera, SIZE));

    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceCamera {
                    camera,
                    orthographic_size: 0.,
                    plane_distance: 2.,
                },
                ..overlay()
            }),
        )
        .unwrap();
    let live = camera_canvas_draw(&mut f, camera, SIZE);
    assert_eq!(
        live[0].canvas_camera.unwrap().world_per_pixel.to_bits(),
        (14_f32 / 480.).to_bits()
    );
    let unchanged = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert!(Arc::ptr_eq(
        &unchanged,
        &prepare(&mut f.world, &f.fonts, SIZE).unwrap()
    ));
    assert_eq!(live, camera_canvas_draw(&mut f, camera, SIZE));

    f.world
        .set_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 9.,
                ..Camera::default()
            }),
        )
        .unwrap();
    let resized_size = camera_canvas_draw(&mut f, camera, SIZE);
    assert_eq!(resized_size[0].canvas_camera.unwrap().camera, camera);
    assert_eq!(
        resized_size[0]
            .canvas_camera
            .unwrap()
            .world_per_pixel
            .to_bits(),
        (18_f32 / 480.).to_bits()
    );
}

fn camera_canvas_draw(
    f: &mut Fixture,
    camera: ComponentHandle,
    viewport: [u32; 2],
) -> Vec<super::presentation::UiDraw> {
    let retained = prepare(&mut f.world, &f.fonts, viewport).unwrap();
    let (cold_plan, _) = full(&f.world, &f.fonts, viewport).unwrap();
    let cold = UiPresentation::from_plan(&cold_plan);
    assert_eq!(retained.presentation.draws, cold.draws);
    let selected: Vec<_> = retained
        .presentation
        .draws
        .iter()
        .filter(|draw| {
            draw.canvas_camera
                .is_some_and(|owner| owner.camera == camera)
        })
        .cloned()
        .collect();
    assert!(!selected.is_empty(), "camera-owned canvas has no draws");
    selected
}

#[path = "extraction_patch_tests.rs"]
mod patch_tests;
#[path = "extraction_camera_tests.rs"]
mod camera_tests;
