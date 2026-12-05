//! The UI frame on a real adapter (lavapipe in CI): the runs of UI draws that a game's shader
//! draws are drawn by that shader into their rectangles of the layer atlas, after the work the
//! game recorded. A pixel read of the atlas sees the texels, rows bottom first.
//!
//! The shaders are the synthetic ones of the mesh draw tests: `flat` writes its material's tint
//! and `layers` blends a second pass by its alpha. Every expected texel comes from the tints, the
//! rectangles and the clear, with channel values of 0 or 1 that any encoding keeps.

use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialEdit, MaterialId, OffscreenWork, RendererListDesc, TextureRef,
};
use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, CanvasRenderer, FontBook, RectTransform, UiExtraUv, UiGeometry, UiLimits,
    UiTexture, UiVertex,
    contribution::extract_ui,
    presentation::{CanvasCamera, UiDraw, UiDrawKind, UiLayers, UiMaterial, UiPresentation},
};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, ObjectDesc, ObjectHandle, ParentSpace, presentation::Camera,
};

use super::super::super::flush::FlushOutcome;
use super::super::super::frame::{FrameWork, Settings, adapt_snapshot};
use super::super::super::ids;
use super::super::super::kernels::PlayerKernels;
use super::super::super::ui_frame::{UiFrame, atlas_id};
use super::super::support::{available, snapshot, world};
use super::{
    BLUE, GREEN, MESH, Mat4, RED, World, byte, draw_mesh, flat, host, identity_view, left_half,
    scene, stored,
};

/// The viewport the runs are planned in: eight texels square.
const SIDE: u32 = 8;
/// The largest side the atlas may grow to.
const LIMIT: u32 = 64;
const ZERO: [u8; 4] = [0; 4];
const READ: u64 = 7;

pub(super) mod camera_scratch;
pub(super) mod clip_rect;
pub(super) mod globals;
pub(super) mod screen_space;

fn material(world: &World, id: MaterialId) -> UiMaterial {
    UiMaterial {
        id,
        generation: world.material(id).unwrap().generation,
    }
}

/// A white graphic draw of the rectangle `x, y, width, height` of the viewport, lower left origin.
pub(in crate::offscreen::tests) fn quad(
    material: Option<UiMaterial>,
    texture: Option<UiTexture>,
    rect: [f32; 4],
) -> UiDraw {
    let [x, y, width, height] = rect;
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [x, y, 0.],
            [x + width, y, 0.],
            [x + width, y + height, 0.],
            [x, y + height, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        distance_field: None,
        corner_colors: None,
        extra_uv: Default::default(),
        texture,
        material,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        clip_rect: [0, 0, SIDE, SIDE],
    }
}

fn plan(draws: Vec<UiDraw>) -> (UiPresentation, UiLayers) {
    let plan = UiPresentation {
        draws,
        ..UiPresentation::default()
    };
    let layers = plan.layers([SIDE, SIDE], LIMIT);
    (plan, layers)
}

/// What a flush of the frame's work and then the UI frame left in the atlas, rows bottom first.
struct Atlas {
    texels: Vec<[u8; 4]>,
    width: u32,
    outcome: FlushOutcome,
}

impl Atlas {
    fn at(&self, column: u32, row: u32) -> [u8; 4] {
        self.texels[(row * self.width + column) as usize]
    }

    /// Whether the texel at column `x` and row `y` is `expected` for every texel of the rectangle.
    fn is(&self, [x, y, width, height]: [u32; 4], expected: [u8; 4]) -> bool {
        (y..y + height).all(|row| (x..x + width).all(|column| self.at(column, row) == expected))
    }
}

/// Builds the UI frame and an untouched host snapshot, with the number of host records.
fn frame_snapshot(
    world: &mut World,
    plan: &UiPresentation,
    layers: &UiLayers,
) -> (UiFrame, GraphicsSnapshot, usize) {
    let frame = UiFrame::new(plan, layers, [SIDE, SIDE]).expect("the plan has runs");
    let mut frame_snapshot = snapshot(world);
    frame_snapshot.include_materials(
        world,
        plan.draws.iter().filter_map(|d| d.material).map(|m| m.id),
    );
    let own = frame_snapshot.work.len();
    frame.register(&mut frame_snapshot);
    (frame, frame_snapshot, own)
}

/// Flushes a frame snapshot with the meshes the game stores and reads the atlas back.
fn flush_atlas(
    frame: &UiFrame,
    mut frame_snapshot: GraphicsSnapshot,
    meshes: &dyn crate::offscreen::assets::Assets,
) -> Atlas {
    let [width, height] = frame.atlas_size();
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let work = crate::offscreen::FrameWork {
        snapshot: &frame_snapshot,
        ui: Some(frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let outcome = host.flush_work(work, &frame.assets(meshes)).unwrap();
    frame_snapshot.work = vec![OffscreenWork::ReadPixels {
        request: READ,
        texture: atlas_id(),
        x: 0,
        y: 0,
        width,
        height,
    }];
    let read = host.flush(&frame_snapshot, meshes).unwrap();
    let answer = read
        .pixels
        .iter()
        .find(|answer| answer.request == READ)
        .expect("the atlas was read");
    let texels = answer
        .rgba
        .chunks_exact(4)
        .map(|texel| std::array::from_fn(|channel| byte(texel[channel])))
        .collect();
    Atlas {
        texels,
        width,
        outcome,
    }
}

fn draw(
    world: &mut World,
    plan: &UiPresentation,
    layers: &UiLayers,
    meshes: &dyn crate::offscreen::assets::Assets,
) -> Atlas {
    let (frame, snapshot, _) = frame_snapshot(world, plan, layers);
    flush_atlas(&frame, snapshot, meshes)
}

#[test]
fn a_material_draw_fills_its_run_with_the_programs_colour() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [3., 2., 4., 3.],
    )]);
    assert_eq!(layers.runs[0].atlas, [0, 0, 4, 3]);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.is([0, 0, 4, 3], RED),
        "the run {:?}, failures {:?}",
        atlas.texels,
        atlas.outcome.report.failures
    );
    assert!(atlas.is([4, 0, 4, 8], ZERO), "right of the run");
    assert!(atlas.is([0, 3, 8, 5], ZERO), "above the run");
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
}

#[test]
fn a_draw_at_its_canvas_planes_depth_still_fills_its_run() {
    // Old World's top-bar numbers sit at depth 100, the plane of their camera canvas.
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let mut near = quad(Some(material(&world, red)), None, [0., 0., 4., 3.]);
    let mut far = quad(Some(material(&world, red)), None, [4., 0., 4., 3.]);
    for corner in &mut near.corners {
        corner[2] = -100.;
    }
    for corner in &mut far.corners {
        corner[2] = 100.;
    }
    let (plan, layers) = plan(vec![near, far]);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(atlas.is([0, 0, 8, 3], RED), "the run");
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
}

/// `count` runs that each cover the whole viewport, in the colours of `materials` in turn, with a
/// default draw between them.
fn full_screen_runs(materials: &[UiMaterial], count: usize) -> (UiPresentation, UiLayers) {
    plan(
        (0..count)
            .flat_map(|number| {
                [
                    quad(
                        Some(materials[number % materials.len()]),
                        None,
                        [0., 0., 8., 8.],
                    ),
                    quad(None, None, [0., 0., 1., 1.]),
                ]
            })
            .collect(),
    )
}

#[test]
fn more_runs_than_one_page_holds_are_all_drawn_in_their_own_places() {
    let mut world = world();
    let colours = [
        (flat(&mut world, [1.0, 0.0, 0.0, 1.0]), RED),
        (flat(&mut world, [0.0, 1.0, 0.0, 1.0]), GREEN),
        (flat(&mut world, [0.0, 0.0, 1.0, 1.0]), BLUE),
    ];
    let materials: Vec<_> = colours
        .iter()
        .map(|(id, _)| material(&world, *id))
        .collect();
    let (plan, layers) = full_screen_runs(&materials, 7);
    assert_eq!(layers.runs.len(), 7, "{:?}", layers.too_large);
    assert!(layers.too_large.is_empty());
    assert_ne!(
        layers.atlas_size,
        [SIDE, SIDE],
        "seven screens need more than one page"
    );

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    for (number, run) in layers.runs.iter().enumerate() {
        let (_, colour) = colours[number % colours.len()];
        assert!(
            atlas.is(run.atlas, colour),
            "run {number} at {:?}",
            run.atlas
        );
    }
    assert!(atlas.outcome.report.failures.is_empty());
}

#[test]
fn a_run_that_covers_the_whole_screen_is_drawn_whole() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [-4., -4., 20., 20.],
    )]);
    assert_eq!(layers.runs[0].atlas, [0, 0, SIDE, SIDE]);
    assert_eq!(layers.atlas_size, [SIDE, SIDE]);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(atlas.is([0, 0, SIDE, SIDE], RED));
}

#[test]
fn a_span_per_material_draws_each_with_its_own_shader_state() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let blue = flat(&mut world, [0.0, 0.0, 1.0, 1.0]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, red)), None, [0., 0., 2., 2.]),
        quad(Some(material(&world, blue)), None, [2., 0., 2., 2.]),
    ]);
    assert_eq!(layers.runs.len(), 1);
    assert_eq!(layers.runs[0].spans.len(), 2);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(atlas.is([0, 0, 2, 2], RED));
    assert!(atlas.is([2, 0, 2, 2], BLUE));
}

#[test]
fn a_later_overlapping_run_starts_with_transparent_scratch_pixels() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let green = flat(&mut world, [0.0, 1.0, 0.0, 1.0]);
    let mut partial = quad(Some(material(&world, green)), None, [0., 0., 8., 8.]);
    partial.triangle_uv = Some([[0., 0.], [1., 0.], [1., 1.]]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, red)), None, [0., 0., 8., 8.]),
        quad(None, None, [0., 0., 1., 1.]),
        partial,
    ]);
    assert_eq!(layers.runs.len(), 2);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    let second = layers.runs[1].atlas;
    assert_eq!(atlas.at(second[0] + 1, second[1] + 1), GREEN);
    assert_eq!(atlas.at(second[0] + 1, second[1] + 6), ZERO);
}

#[test]
fn a_run_lands_in_its_atlas_rectangle_and_not_where_it_sits_on_screen() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let green = flat(&mut world, [0.0, 1.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, red)), None, [5., 5., 3., 3.]),
        quad(None, None, [0., 0., 1., 1.]),
        quad(Some(material(&world, green)), None, [0., 4., 2., 2.]),
    ]);
    assert_eq!(layers.runs.len(), 2);
    assert_eq!(layers.runs[0].atlas, [0, 0, 3, 3]);
    assert_eq!(layers.runs[1].atlas, [3, 0, 2, 2]);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.is([0, 0, 3, 3], RED),
        "the first run: {:?}; failures {:?}",
        atlas.texels,
        atlas.outcome.report.failures
    );
    assert!(atlas.is([3, 0, 2, 2], GREEN), "the second run");
    assert!(atlas.is([5, 0, 3, 8], ZERO));
}

#[test]
fn overlay_ui_runs_after_the_games_own_work_and_preserves_host_ordinals() {
    let (mut world, _drawn) = scene();
    identity_view(&mut world);
    let blue = flat(&mut world, [0.0, 0.0, 1.0, 1.0]);
    draw_mesh(&mut world, (MESH, Mat4::IDENTITY), blue, (0, -1));
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [0., 0., 8., 8.],
    )]);
    let (frame, snapshot, own) = frame_snapshot(&mut world, &plan, &layers);
    assert!(own > 0, "the game recorded work of its own");
    assert_eq!(
        snapshot.work.len(),
        own,
        "UI work does not splice the snapshot"
    );

    let atlas = flush_atlas(&frame, snapshot, &stored([(MESH, left_half())]));

    assert!(atlas.is([0, 0, 8, 8], RED));
    assert!(atlas.outcome.report.failures.is_empty());
}

#[test]
fn a_draws_image_is_the_main_texture_of_its_span() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let used = material(&world, red);
    let identity = (1 << 40) + 3;
    let (plan, layers) = plan(vec![
        quad(
            Some(used),
            Some(UiTexture::Image(identity)),
            [0., 0., 2., 2.],
        ),
        quad(
            Some(used),
            Some(UiTexture::Image(identity + 1)),
            [2., 0., 2., 2.],
        ),
        quad(Some(used), None, [4., 0., 2., 2.]),
    ]);
    let frame = UiFrame::new(&plan, &layers, [SIDE, SIDE]).unwrap();
    let blocks: Vec<_> = frame
        .work()
        .filter_map(|work| match work {
            OffscreenWork::DrawMesh { block, .. } => Some(
                block
                    .iter()
                    .flat_map(|block| &block.textures)
                    .map(|(name, slot)| (name.clone(), slot.texture.clone()))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .collect();

    assert_eq!(
        blocks,
        [
            vec![("_MainTex".to_owned(), TextureRef::Asset(identity))],
            vec![("_MainTex".to_owned(), TextureRef::Asset(identity + 1))],
            vec![],
        ]
    );
}

/// A white square of `half` units around the centre of its rectangle, as a canvas mesh.
fn square(half: f32) -> std::sync::Arc<UiGeometry> {
    let corners = [[-half, -half], [-half, half], [half, half], [half, -half]];
    let vertices = corners
        .map(|[x, y]| UiVertex {
            position: [x, y, 0.],
            uv: [0., 0.],
            color: [1.; 4],
            extra_uv: UiExtraUv::default(),
        })
        .to_vec();
    std::sync::Arc::new(UiGeometry::new(vertices, vec![0, 1, 2, 2, 3, 0]).unwrap())
}

pub(in crate::offscreen::tests) fn ui_element(
    world: &mut World,
    parent: ObjectHandle,
    parts: Vec<ComponentDesc>,
) {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    world
        .set_parent(object, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    for part in parts {
        world.add_component(object, part).unwrap();
    }
}

fn canvas_renderer(
    geometry: std::sync::Arc<UiGeometry>,
    drawn: Option<MaterialId>,
) -> ComponentDesc {
    ComponentDesc::CanvasRenderer(CanvasRenderer {
        geometry: Some(geometry),
        material_count: u32::from(drawn.is_some()),
        world_material: drawn,
        ..CanvasRenderer::default()
    })
}

#[test]
fn an_old_world_style_silhouette_widget_draws_through_its_material() {
    // The widget's image has no sprite, a material of the game's shader and a nested canvas that
    // overrides the sorting with order 7. Plain quads sit under it and over it.
    let mut world = world();
    let silhouette = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Canvas::default()
            }),
        )
        .unwrap();
    ui_element(&mut world, root, vec![canvas_renderer(square(4.), None)]);
    let widget = vec![
        ComponentDesc::Canvas(Canvas {
            override_sorting: true,
            sorting_order: 7,
            ..Canvas::default()
        }),
        canvas_renderer(square(2.), Some(silhouette)),
    ];
    ui_element(&mut world, root, widget);
    let over = Canvas {
        override_sorting: true,
        sorting_order: 9,
        ..Canvas::default()
    };
    ui_element(
        &mut world,
        root,
        vec![
            ComponentDesc::Canvas(over),
            canvas_renderer(square(1.), None),
        ],
    );
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let extracted = extract_ui(&world, &fonts, [SIDE, SIDE]).unwrap();
    let plan = UiPresentation::from_plan(&extracted);
    let materials: Vec<_> = plan
        .draws
        .iter()
        .map(|draw| draw.material.is_some())
        .collect();
    assert_eq!(
        materials,
        [false, true, false],
        "sorted by the nested canvas order"
    );
    let layers = plan.layers([SIDE, SIDE], LIMIT);
    assert_eq!(layers.runs.len(), 1);
    assert_eq!(layers.runs[0].bounds, [2, 2, 4, 4]);

    let overlay = worldrunner_render_scene::simulation::UiOverlay::from_presentation(
        &plan,
        &std::collections::BTreeMap::new(),
        &layers,
    )
    .unwrap();
    assert_eq!(
        overlay.quad_count(),
        3,
        "the plain draws and one quad for the run"
    );

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.is([0, 0, 4, 4], RED),
        "the silhouette is the program's colour"
    );
    assert!(atlas.is([4, 0, 4, 8], ZERO));
    assert!(atlas.outcome.report.failures.is_empty());
}

#[test]
fn a_shader_that_cannot_load_leaves_the_run_empty_and_counts_it() {
    let mut world = world();
    let missing = super::material(&mut world, "no-such-shader", [1.0; 4], [0.0; 4]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, missing)),
        None,
        [0., 0., 4., 4.],
    )]);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.is([0, 0, 8, 8], ZERO),
        "the clear is all the atlas holds"
    );
    let report = &atlas.outcome.report;
    assert!(
        report
            .failures
            .keys()
            .any(|name| name.starts_with("shader")),
        "{:?} {:?}",
        report.failures,
        report.skipped
    );
}

/// The six components a canvas mesh carries beyond `u` and `v`, in the order `UiExtraUv::to_array`
/// has them, and the corners (bottom left, bottom right, top right, top left) at which each one is
/// 1. The others are 0.
const HIGH_AT: [&[usize]; 6] = [&[0], &[1], &[2], &[3], &[0, 1], &[2, 3]];

/// The draw of a full-screen quad whose corner `c` carries the component values `HIGH_AT` gives.
fn texcoord_quad(material: UiMaterial) -> UiDraw {
    let mut draw = quad(Some(material), None, [0., 0., 8., 8.]);
    draw.extra_uv = std::array::from_fn(|corner| {
        UiExtraUv::from_array(std::array::from_fn(|component| {
            f32::from(u8::from(HIGH_AT[component].contains(&corner)))
        }))
    });
    draw
}

/// The atlas texel at the middle of the run's corner `corner`: the pixel nearest that corner.
fn corner_texel(atlas: &Atlas, corner: usize) -> [u8; 4] {
    let last = SIDE - 1;
    let [column, row] = [[0, 0], [last, 0], [last, last], [0, last]][corner];
    atlas.at(column, row)
}

/// Draws the quad of `texcoord_quad` with the shader of `file` and checks the three components
/// it writes, `first..first + 3` of `HIGH_AT`, at every corner: a texel near a corner is near that
/// corner's value, so a component is high where it is 1 and low where it is 0.
fn check_texcoords(file: &str, first: usize) {
    let mut world = world();
    let program = super::material(&mut world, file, [1.0; 4], [0.0; 4]);
    let (plan, layers) = plan(vec![texcoord_quad(material(&world, program))]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    for corner in 0..4 {
        let texel = corner_texel(&atlas, corner);
        for channel in 0..3 {
            let high = HIGH_AT[first + channel].contains(&corner);
            let value = texel[channel];
            assert!(
                if high { value > 200 } else { value < 100 },
                "{file} component {} at corner {corner} is {value}, expected {}",
                first + channel,
                if high { "high" } else { "low" }
            );
        }
    }
}

#[test]
fn a_game_material_ui_draw_uses_screen_globals_and_screen_pixel_projection() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [2., 3., 5., 4.],
    )]);
    let frame = UiFrame::new(&plan, &layers, [1280, 720]).unwrap();
    world
        .set_global_property(
            worldrunner_world_simulation::graphics::PropertyValue::Vector(
                "_ProjectionParams".to_owned(),
                [1.0, 0.3, 1000.0, 0.001],
            ),
        )
        .unwrap();
    let mut snapshot = snapshot(&mut world);
    snapshot.include_materials(&world, [red]);
    frame.register(&mut snapshot);
    let mut available = available(&snapshot, 1, &[]);
    let mesh = 1_u64 << 62;
    available.meshes.insert(mesh);
    available.sub_meshes.insert(mesh, vec![6]);
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &available,
        &Settings {
            screen: Some([1280, 720]),
            ..Settings::default()
        },
        false,
        None,
    );
    let draw = adapted
        .frame
        .records
        .iter()
        .find_map(|record| match record {
            Record::Draws(draw) => Some(draw),
            _ => None,
        })
        .expect("the game-material UI run is drawn");

    assert_eq!(frame.atlas_size(), [8, 8]);
    assert_eq!(
        draw.target.colors[0].texture,
        ids::render_texture(
            worldrunner_world_simulation::graphics::RenderTextureId::from_bits(
                (1 << 32) | 0xFFFF_FFFE
            )
        )
    );
    assert_eq!(layers.runs[0].atlas, [0, 0, 5, 4]);
    assert_eq!(
        draw.values.values.get("_ScreenParams"),
        Some(&PropertyValue::Vector([
            1280.0,
            720.0,
            1.0 + 1.0 / 1280.0,
            1.0 + 1.0 / 720.0,
        ])),
        "the shader's screen globals describe the display, not the atlas"
    );
    assert!(
        draw.values.values.get("_ProjectionParams").is_none(),
        "screen-space UI draws have no inherited camera projection parameters"
    );
    let renderer = &adapted.frame.renderers[&draw.draws[0].renderer];
    assert_eq!(
        renderer.per_draw.values.get("unity_ObjectToWorld"),
        Some(&PropertyValue::Matrix(Mat4::IDENTITY.to_cols_array()))
    );
    let PropertyValue::Matrix(view) = draw.values.values.get("unity_MatrixV").unwrap() else {
        panic!("UI view matrix is not a matrix");
    };
    assert_eq!(
        view.map(f32::to_bits),
        Mat4::IDENTITY.to_cols_array().map(f32::to_bits)
    );
    let PropertyValue::Matrix(view_projection) = draw.values.values.get("unity_MatrixVP").unwrap()
    else {
        panic!("UI view-projection matrix is not a matrix");
    };
    let width = 1280.0_f32;
    let height = 720.0_f32;
    let x_pixels_per_canvas_pixel = view_projection[0].abs() * width * 0.5;
    let y_pixels_per_canvas_pixel = view_projection[5].abs() * height * 0.5;
    assert_eq!(x_pixels_per_canvas_pixel.to_bits(), 1.0_f32.to_bits());
    assert_eq!(y_pixels_per_canvas_pixel.to_bits(), 1.0_f32.to_bits());
}

#[test]
fn a_draw_gives_the_first_set_its_third_and_fourth_components_and_the_second_set_per_corner() {
    check_texcoords("texcoords_first", 0);
}

#[test]
fn a_draw_gives_the_second_set_all_four_components_per_corner() {
    check_texcoords("texcoords_second", 3);
}

fn rejected_camera_placement(create_list: bool) -> String {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let mut draw = quad(Some(material(&world, red)), None, [0., 0., 8., 8.]);
    set_ui_queue(&mut world, red);
    draw.canvas_camera = Some(CanvasCamera { camera, layer: 0 });
    if create_list {
        camera_list(&mut world, camera);
    }
    let (plan, layers) = plan(vec![draw]);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let meshes = stored([]);
    let work = crate::offscreen::FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let error = match host.flush_work(work, &frame.assets(&meshes)) {
        Ok(_) => panic!("camera {camera:?} must not draw without a matching renderer list draw"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains(&format!("camera {camera:?}")), "{error}");
    error
}

#[test]
fn camera_spans_without_a_matching_ui_draw_are_refused() {
    for create_list in [false, true] {
        let error = rejected_camera_placement(create_list);
        assert!(error.contains("missing UI placement"), "{error}");
        assert!(error.contains("no matching renderer list draw"), "{error}");
    }
}

pub(crate) fn set_ui_queue(world: &mut World, id: MaterialId) {
    world
        .edit_material(id, MaterialEdit::RenderQueue(3000))
        .unwrap();
}

fn camera_list(world: &mut World, camera: ComponentHandle) -> u64 {
    world
        .record_offscreen(OffscreenWork::Cull {
            id: 1,
            camera,
            culling_mask: 1,
            planes: vec![],
            options: 0,
        })
        .unwrap();
    world
        .create_renderer_list(RendererListDesc::Draw {
            cull: 1,
            pass_tags: vec!["Alpha".into()],
            queue_min: 2501,
            queue_max: 5000,
            layer_mask: u32::MAX,
            rendering_layer_mask: u32::MAX,
            sorting: 0,
            per_object: 0,
            override_material: None,
            override_pass: 0,
        })
        .unwrap()
}

pub(crate) fn draw_camera_list(world: &mut World, camera: ComponentHandle) {
    let list = camera_list(world, camera);
    world
        .record_offscreen(OffscreenWork::DrawRendererList { list })
        .unwrap();
}

fn canvas_with_two_cameras() -> (World, [ComponentHandle; 2], UiPresentation) {
    let mut world = world();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let cameras = std::array::from_fn(|_| {
        world
            .add_component(owner, ComponentDesc::Camera(Camera::default()))
            .unwrap()
    });
    let red = flat(&mut world, [1., 0., 0., 1.]);
    set_ui_queue(&mut world, red);
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    let mode = CanvasMode::ScreenSpaceCamera {
        camera: cameras[1],
        orthographic_size: 4.,
        plane_distance: 10.,
    };
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode,
                ..Canvas::default()
            }),
        )
        .unwrap();
    ui_element(
        &mut world,
        root,
        vec![canvas_renderer(square(4.), Some(red))],
    );
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let extracted = extract_ui(&world, &fonts, [SIDE, SIDE]).unwrap();
    (world, cameras, UiPresentation::from_plan(&extracted))
}

#[test]
fn shared_object_camera_list_draw_from_the_assigned_camera_places_the_canvas() {
    let (mut world, [_, camera], plan) = canvas_with_two_cameras();
    draw_camera_list(&mut world, camera);
    let layers = plan.layers([SIDE, SIDE], LIMIT);
    assert_eq!(layers.runs.len(), 1);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.is(layers.runs[0].atlas, RED),
        "the assigned camera places the canvas"
    );
    assert!(atlas.outcome.report.failures.is_empty());
}

#[test]
fn shared_object_camera_list_draw_from_the_first_camera_leaves_the_canvas_missing() {
    let (mut world, [first, assigned], plan) = canvas_with_two_cameras();
    draw_camera_list(&mut world, first);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &plan.layers([SIDE, SIDE], LIMIT));
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let work = crate::offscreen::FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let error = match host.flush_work(work, &frame.assets(&stored([]))) {
        Ok(_) => panic!("the first camera cannot place the second camera's canvas"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains(&format!("missing UI placement for camera {assigned:?}")),
        "{error}"
    );
}
