use super::*;
use crate::{LocalTransform, ObjectDesc, ParentSpace, WorldSettings, handles::arena_visits};

fn mesh(world: &mut World, owner: ObjectHandle) -> (ComponentHandle, ComponentHandle) {
    let renderer = world
        .add_component(owner, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap();
    let filter = world
        .add_component(
            owner,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 1,
                drawn_mesh: 1,
            }),
        )
        .unwrap();
    (renderer, filter)
}

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn captured(world: &mut World, mask: u32) -> Vec<ComponentHandle> {
    let index = world.set_for(mask).unwrap();
    world.graphics.render_sets.sets[index as usize].clone()
}

fn check_masks(world: &mut World) {
    for mask in [0, 1, 1 << 4, u32::MAX] {
        let scan = world.drawable_renderers(mask);
        assert_eq!(captured(world, mask), scan, "mask {mask:#x}");
    }
}

#[test]
fn perf20_renderer_unchanged_update_does_not_scan_component_arena() {
    let mut world = world();
    let owner = object(&mut world);
    let (renderer, _) = mesh(&mut world, owner);
    for _ in 0..64 {
        object(&mut world);
    }
    assert_eq!(captured(&mut world, 1), [renderer]);
    world.graphics.begin_frame();
    world.enable_graphics_measurements();
    arena_visits();
    assert_eq!(captured(&mut world, 1), [renderer]);
    assert!(captured(&mut world, 1 << 4).is_empty());
    let visits = arena_visits();
    let scans = world.take_graphics_measurements().unwrap().renderer_scans;
    eprintln!("unchanged renderer update: {scans} scans, {visits} arena slots");
    assert_eq!((scans, visits), (0, 0));
}

#[test]
fn perf20_renderer_index_matches_scan_across_component_edits() {
    let mut world = world();
    let first = object(&mut world);
    let second = object(&mut world);
    let (a, filter) = mesh(&mut world, first);
    let (b, _) = mesh(&mut world, second);
    check_masks(&mut world);
    world.remove_component(a).unwrap();
    check_masks(&mut world);
    let mut renderer = MeshRenderer::default();
    let reused = world
        .add_component(first, ComponentDesc::MeshRenderer(renderer.clone()))
        .unwrap();
    assert_eq!(captured(&mut world, 1), [reused, b]);
    check_masks(&mut world);
    for enabled in [false, true] {
        renderer.switches.enabled = enabled;
        world
            .set_component(reused, ComponentDesc::MeshRenderer(renderer.clone()))
            .unwrap();
        check_masks(&mut world);
    }
    world
        .set_component(filter, ComponentDesc::MeshFilter(MeshFilter::default()))
        .unwrap();
    check_masks(&mut world);
    world
        .set_component(
            filter,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 2,
                drawn_mesh: 2,
            }),
        )
        .unwrap();
    check_masks(&mut world);
}

#[test]
fn perf20_renderer_index_matches_scan_across_object_edits() {
    let mut world = world();
    let root = object(&mut world);
    let first = object(&mut world);
    let second = object(&mut world);
    mesh(&mut world, first);
    mesh(&mut world, second);
    check_masks(&mut world);
    world.set_layer(first, 4).unwrap();
    check_masks(&mut world);
    world.set_active(root, false).unwrap();
    world
        .set_parent(first, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    check_masks(&mut world);
    world.set_active(root, true).unwrap();
    world
        .set_local_transform(
            root,
            LocalTransform {
                translation: glam::Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    check_masks(&mut world);
    world.destroy_object(first).unwrap();
    check_masks(&mut world);
}

#[test]
fn perf20_renderer_index_handles_construction_staging_and_log_overflow() {
    let mut world = world();
    let construction = world.begin_construction().unwrap();
    let owner = world
        .create_object_in(construction, ObjectDesc::default())
        .unwrap();
    let (_, filter) = mesh(&mut world, owner);
    check_masks(&mut world);
    world.publish_construction(construction).unwrap();
    check_masks(&mut world);
    world.stage_for_test();
    world
        .set_component(filter, ComponentDesc::MeshFilter(MeshFilter::default()))
        .unwrap();
    check_masks(&mut world);
    world.roll_back_for_test();
    check_masks(&mut world);
    for i in 0..4100 {
        world
            .set_layer(owner, if i % 2 == 0 { 0 } else { 4 })
            .unwrap();
    }
    check_masks(&mut world);
}

const MASKS: [u32; 4] = [0, 1, 1 << 4, u32::MAX];

/// Starts a frame and reads every mask in `masks`, which must equal the full scan. Returns the
/// sets by mask and the (builds, reuses) the frame counted.
fn frame(world: &mut World, masks: &[u32]) -> (BTreeMap<u32, Vec<ComponentHandle>>, u64, u64) {
    world.graphics.begin_frame();
    world.enable_graphics_measurements();
    world.take_graphics_measurements();
    let mut sets = BTreeMap::new();
    for &mask in masks {
        let scan = world.drawable_renderers(mask);
        let set = captured(world, mask);
        assert_eq!(set, scan, "mask {mask:#x}");
        sets.insert(mask, set);
    }
    let metrics = world.take_graphics_measurements().unwrap();
    (sets, metrics.render_set_builds, metrics.render_set_reuses)
}

#[test]
fn render_set_of_an_unchanged_world_is_kept_for_the_next_frame() {
    let mut world = world();
    let owner = object(&mut world);
    let (renderer, _) = mesh(&mut world, owner);
    world.enable_graphics_measurements();
    assert_eq!(captured(&mut world, 1), [renderer]);
    world.graphics.begin_frame();
    assert_eq!(captured(&mut world, 1), [renderer]);
    let metrics = world.take_graphics_measurements().unwrap();
    assert_eq!(
        (metrics.render_set_builds, metrics.render_set_reuses),
        (1, 1)
    );
}

#[test]
fn kept_sets_equal_the_scan_and_keep_their_order_of_first_need() {
    let mut world = world();
    let [first, second, third] = [(); 3].map(|()| object(&mut world));
    for owner in [first, second, third] {
        mesh(&mut world, owner);
    }
    world.set_layer(third, 4).unwrap();
    let masks = [1, 1 << 4, u32::MAX, 0b10001, 0];
    let (before, builds, reuses) = frame(&mut world, &masks);
    assert_eq!((builds, reuses), (masks.len() as u64, 0));
    let reversed: Vec<u32> = masks.iter().rev().copied().collect();
    let (after, builds, reuses) = frame(&mut world, &reversed);
    assert_eq!((builds, reuses), (0, masks.len() as u64));
    assert_eq!(before, after);
    let held = &world.graphics.render_sets.sets;
    for (index, mask) in reversed.iter().enumerate() {
        assert_eq!(held[index], world.drawable_renderers(*mask), "set {index}");
    }
    let (_, builds, reuses) = frame(&mut world, &masks);
    assert_eq!((builds, reuses), (0, masks.len() as u64));
}

struct Scene {
    hidden_root: ObjectHandle,
    root: ObjectHandle,
    first: ObjectHandle,
    second: ObjectHandle,
    off: ObjectHandle,
    renderers: [ComponentHandle; 4],
    filters: [ComponentHandle; 4],
}

fn scene() -> (World, Scene) {
    let mut world = world();
    let [hidden_root, root, first, second, off, third] = [(); 6].map(|()| object(&mut world));
    world.set_active(hidden_root, false).unwrap();
    world
        .set_parent(first, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    world.set_layer(third, 4).unwrap();
    let off_renderer = world
        .add_component(
            off,
            ComponentDesc::MeshRenderer(MeshRenderer {
                switches: crate::RendererSwitches {
                    enabled: false,
                    ..Default::default()
                },
                ..Default::default()
            }),
        )
        .unwrap();
    let off_filter = world
        .add_component(
            off,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 1,
                drawn_mesh: 1,
            }),
        )
        .unwrap();
    let [(a, fa), (b, fb), (c, fc)] = [first, second, third].map(|owner| mesh(&mut world, owner));
    let scene = Scene {
        hidden_root,
        root,
        first,
        second,
        off,
        renderers: [a, b, c, off_renderer],
        filters: [fa, fb, fc, off_filter],
    };
    (world, scene)
}

/// Warms the sets, proves the next frame keeps them, makes `edit`, and requires the frame after
/// to build again and equal the scan, with a different result than before.
fn edit_rebuilds<R>(edit: impl FnOnce(&mut World, &Scene) -> R) {
    let (mut world, scene) = scene();
    let (before, builds, _) = frame(&mut world, &MASKS);
    assert_eq!(builds, MASKS.len() as u64, "the first frame builds");
    let (_, builds, reuses) = frame(&mut world, &MASKS);
    assert_eq!(
        (builds, reuses),
        (0, MASKS.len() as u64),
        "no edit, no build"
    );
    edit(&mut world, &scene);
    let (after, builds, _) = frame(&mut world, &MASKS);
    assert!(builds > 0, "the edit forces a rebuild");
    assert_ne!(before, after, "the edit changes what is drawable");
}

#[test]
fn set_active_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| world.set_active(scene.root, false).unwrap());
}

#[test]
fn set_layer_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| world.set_layer(scene.second, 4).unwrap());
}

#[test]
fn set_parent_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| {
        world
            .set_parent(
                scene.second,
                Some(scene.hidden_root),
                ParentSpace::KeepLocal,
            )
            .unwrap();
    });
}

fn switched(enabled: bool) -> ComponentDesc {
    ComponentDesc::MeshRenderer(MeshRenderer {
        switches: crate::RendererSwitches {
            enabled,
            ..Default::default()
        },
        ..Default::default()
    })
}

#[test]
fn disabling_a_renderer_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| {
        world
            .set_component(scene.renderers[1], switched(false))
            .unwrap();
    });
}

#[test]
fn enabling_a_renderer_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| {
        world
            .set_component(scene.renderers[3], switched(true))
            .unwrap();
    });
}

#[test]
fn changing_a_mesh_filter_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| {
        world
            .set_component(
                scene.filters[1],
                ComponentDesc::MeshFilter(MeshFilter::default()),
            )
            .unwrap();
    });
}

#[test]
fn adding_a_renderer_rebuilds_kept_sets() {
    edit_rebuilds(|world, _| {
        let added = object(world);
        mesh(world, added);
    });
}

#[test]
fn removing_a_renderer_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| world.remove_component(scene.renderers[1]).unwrap());
}

#[test]
fn removing_an_object_rebuilds_kept_sets() {
    edit_rebuilds(|world, scene| world.destroy_object(scene.second).unwrap());
}

#[test]
fn pending_destruction_rebuilds_kept_sets_when_it_retires() {
    let (mut world, scene) = scene();
    let sprite = world
        .add_component(
            scene.off,
            ComponentDesc::Sprite(crate::presentation::SpriteRenderer {
                sprite: Some(crate::presentation::Sprite {
                    identity: 0,
                    texture: 1,
                    rect: [0., 0., 1., 1.],
                    pivot: [0.5; 2],
                    pixels_per_unit: 100.,
                    texture_size: [1, 1],
                    placement: crate::presentation::SpritePlacement::default(),
                }),
                ..Default::default()
            }),
        )
        .unwrap();
    let (before, ..) = frame(&mut world, &MASKS);
    assert!(before[&1].contains(&sprite));
    frame(&mut world, &MASKS);
    // A pending sprite leaves every set at once; a pending mesh renderer stays until retired.
    world.destroy_component(sprite).unwrap();
    world
        .destroy(scene.first, crate::DestroyWhen::EndOfFrame)
        .unwrap();
    let (pending, builds, _) = frame(&mut world, &MASKS);
    assert!(builds > 0 && !pending[&1].contains(&sprite));
    assert!(pending[&1].contains(&scene.renderers[0]));
    frame(&mut world, &MASKS);
    world.finish_phase();
    let (retired, builds, _) = frame(&mut world, &MASKS);
    assert!(builds > 0, "retirement forces a rebuild");
    assert!(!retired[&1].contains(&scene.renderers[0]));
}

#[test]
fn staged_capture_never_reuses_a_kept_set() {
    let (mut world, scene) = scene();
    let (before, ..) = frame(&mut world, &MASKS);
    world.stage_for_test();
    world
        .set_component(
            scene.filters[1],
            ComponentDesc::MeshFilter(MeshFilter::default()),
        )
        .unwrap();
    let (staged, builds, reuses) = frame(&mut world, &MASKS);
    assert_ne!(before, staged);
    assert_eq!((builds, reuses), (MASKS.len() as u64, 0));
    let (_, builds, reuses) = frame(&mut world, &MASKS);
    assert_eq!(
        (builds, reuses),
        (MASKS.len() as u64, 0),
        "staged, so again"
    );
    world.roll_back_for_test();
    let (rolled_back, ..) = frame(&mut world, &MASKS);
    assert_eq!(before, rolled_back);
}

#[cfg(feature = "ui")]
mod canvas {
    use super::*;
    use crate::ui::{
        Canvas, CanvasGroup, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex,
    };
    use std::sync::Arc;

    fn geometry() -> Arc<UiGeometry> {
        let vertices = [(0., 0.), (0., 1.), (1., 1.)].map(|(x, y)| UiVertex {
            position: [x, y, 0.],
            uv: [x, y],
            color: [1.; 4],
            normal: [0.; 3],
            extra_uv: UiExtraUv::default(),
        });
        Arc::new(UiGeometry::new(vertices.into(), vec![0, 1, 2]).unwrap())
    }

    fn drawing() -> CanvasRenderer {
        CanvasRenderer {
            geometry: Some(geometry()),
            ..Default::default()
        }
    }

    struct Ui {
        canvas: ComponentHandle,
        group: ComponentHandle,
        renderer: ComponentHandle,
        rect: ComponentHandle,
    }

    fn ui(world: &mut World) -> Ui {
        let root = object(world);
        let canvas = world
            .add_component(root, ComponentDesc::Canvas(Canvas::default()))
            .unwrap();
        let rect = world
            .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
            .unwrap();
        let group = world
            .add_component(root, ComponentDesc::CanvasGroup(CanvasGroup::default()))
            .unwrap();
        let leaf = object(world);
        world
            .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
            .unwrap();
        world
            .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
            .unwrap();
        let renderer = world
            .add_component(leaf, ComponentDesc::CanvasRenderer(drawing()))
            .unwrap();
        Ui {
            canvas,
            group,
            renderer,
            rect,
        }
    }

    fn ui_edit_rebuilds<R>(edit: impl FnOnce(&mut World, &Ui) -> R) {
        let mut world = world();
        let ui = ui(&mut world);
        let (before, builds, _) = frame(&mut world, &MASKS);
        assert!(before[&1].contains(&ui.renderer));
        assert_eq!(builds, MASKS.len() as u64);
        let (_, builds, reuses) = frame(&mut world, &MASKS);
        assert_eq!((builds, reuses), (0, MASKS.len() as u64));
        edit(&mut world, &ui);
        let (after, builds, _) = frame(&mut world, &MASKS);
        assert!(builds > 0, "the edit forces a rebuild");
        assert_ne!(before, after);
    }

    fn node_reads() -> usize {
        crate::ui::world_graphics::NODE_READS.with(std::cell::Cell::get)
    }

    #[test]
    fn masks_built_in_one_drawable_epoch_read_each_canvas_ancestor_once() {
        let mut world = world();
        let ui = ui(&mut world);
        world.graphics.begin_frame();
        let start = node_reads();
        let sets: Vec<_> = MASKS
            .iter()
            .map(|&mask| captured(&mut world, mask))
            .collect();
        assert_eq!(
            node_reads() - start,
            2,
            "the root and the leaf are read once for every mask"
        );
        assert!(sets[1].contains(&ui.renderer) && sets[3].contains(&ui.renderer));
        for (&mask, set) in MASKS.iter().zip(&sets) {
            assert_eq!(*set, world.drawable_renderers(mask), "mask {mask:#x}");
        }
    }

    #[test]
    fn a_drawable_change_between_masks_reads_the_canvas_again() {
        let mut world = world();
        let ui = ui(&mut world);
        world.graphics.begin_frame();
        assert!(captured(&mut world, 1).contains(&ui.renderer));
        let hidden = CanvasGroup {
            alpha: 0.,
            ..CanvasGroup::default()
        };
        world
            .set_component(ui.group, ComponentDesc::CanvasGroup(hidden))
            .unwrap();
        let set = captured(&mut world, u32::MAX);
        assert!(
            !set.contains(&ui.renderer),
            "a transparent group hides the leaf"
        );
        assert_eq!(set, world.drawable_renderers(u32::MAX));
    }

    #[test]
    fn canvas_renderer_alpha_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| {
            let hidden = CanvasRenderer {
                alpha: 0.,
                ..drawing()
            };
            world
                .set_component(ui.renderer, ComponentDesc::CanvasRenderer(hidden))
                .unwrap();
        });
    }

    #[test]
    fn canvas_renderer_cull_flag_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| {
            let mut culled = drawing();
            culled.flags.cull = true;
            world
                .set_component(ui.renderer, ComponentDesc::CanvasRenderer(culled))
                .unwrap();
        });
    }

    #[test]
    fn canvas_renderer_geometry_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| {
            world
                .set_component(
                    ui.renderer,
                    ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
                )
                .unwrap();
        });
    }

    #[test]
    fn canvas_group_alpha_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| {
            let group = CanvasGroup {
                alpha: 0.,
                ..Default::default()
            };
            world
                .set_component(ui.group, ComponentDesc::CanvasGroup(group))
                .unwrap();
        });
    }

    #[test]
    fn disabling_the_canvas_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| {
            let canvas = Canvas {
                enabled: false,
                ..Default::default()
            };
            world
                .set_component(ui.canvas, ComponentDesc::Canvas(canvas))
                .unwrap();
        });
    }

    #[test]
    fn removing_the_rect_transform_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| world.remove_component(ui.rect).unwrap());
    }

    #[test]
    fn pending_canvas_renderer_rebuilds_kept_sets() {
        ui_edit_rebuilds(|world, ui| world.destroy_component(ui.renderer).unwrap());
    }
}
