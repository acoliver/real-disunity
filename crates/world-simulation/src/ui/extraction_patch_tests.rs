//! Row patching for edits of leaf objects: the retained output equals the full walk and
//! rebuilds no more than the rows.
use super::super::contribution::UiGraphicContribution;
use super::*;
use crate::graphics::MaterialId;

#[test]
fn render_only_edits_on_two_hosts_patch_one_warm_partition() {
    let mut f = fixture();
    let before = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();

    let mut run = TextRun::new(f.font);
    run.text = "new group host text".into();
    f.world
        .set_component(f.text, ComponentDesc::Text(run))
        .unwrap();
    f.world
        .set_component(
            f.renderers[1],
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                color: [0.1, 0.2, 0.3, 0.4],
                clip_rect: Some([-10., -10., 20., 20.]),
                ..renderer(mesh(false))
            }),
        )
        .unwrap();
    let (patched, refresh) = prepare_with_counts(&mut f);
    let work = counts();
    equal(&mut f, SIZE);
    assert_ne!(before.plan.texts, patched.plan.texts);
    assert_ne!(before.graphics, patched.graphics);
    assert_eq!(refresh, [2, 0, 0], "refresh work: {work:?}");
    assert_eq!(work, [((Work::Rows, Some(f.roots[0])), 1)].into());
}

/// Many leaves edited in one update are patched by one walk of their canvas's rectangles, and
/// the merged rows keep the order of a full walk.
#[test]
fn many_leaf_edits_build_their_rows_in_one_pass() {
    let mut f = fixture();
    let root = f.roots[0];
    let leaves: Vec<_> = (0..8)
        .map(|_| {
            let (leaf, text) = text_leaf(&mut f, Some(root), "AAA");
            let graphic = f
                .world
                .add_component(leaf, ComponentDesc::CanvasRenderer(renderer(mesh(false))))
                .unwrap();
            (text, graphic)
        })
        .collect();
    equal(&mut f, SIZE);
    // Every other leaf, so that kept rows lie between the replaced ones.
    for (index, &(text, graphic)) in leaves.iter().enumerate().step_by(2) {
        let mut run = TextRun::new(f.font);
        // An empty run and a culled-away mesh drop rows that the partition held.
        run.text = if index == 2 { "" } else { "BBB" }.into();
        f.world
            .set_component(text, ComponentDesc::Text(run))
            .unwrap();
        let mut drawn = renderer(mesh(true));
        drawn.color = [0.1, 0.2, 0.3, 0.4];
        if index == 4 {
            drawn.geometry = None;
        }
        f.world
            .set_component(graphic, ComponentDesc::CanvasRenderer(drawn))
            .unwrap();
    }
    let (_, refresh) = prepare_with_counts(&mut f);
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(refresh, [4, 0, 0], "refresh work: {work:?}");
    assert_eq!(work, [((Work::Rows, Some(root)), 1)].into());
}

fn sorting_sprite(texture: u64, order: i32) -> crate::presentation::SpriteRenderer {
    use crate::presentation::{Sprite, SpritePlacement, SpriteRenderer};

    SpriteRenderer {
        sprite: Some(Sprite {
            identity: texture,
            texture,
            rect: [0., 0., 8., 8.],
            pivot: [0.5; 2],
            pixels_per_unit: 8.,
            texture_size: [8, 8],
            placement: SpritePlacement::FullRect,
        }),
        sorting_order: order,
        ..Default::default()
    }
}

fn grouped_ui_fixture() -> Fixture {
    use crate::ui::{Canvas, CanvasMode, TextSpan, UiLinkId};

    let mut f = fixture();
    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::WorldSpace,
                ..Default::default()
            }),
        )
        .unwrap();
    f.world
        .add_component(
            f.branches[0],
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: -3,
                ..Default::default()
            }),
        )
        .unwrap();
    let mut linked = TextRun::new(f.font);
    linked.text = "AAA".into();
    linked.spans.push(TextSpan {
        range: 0..3,
        color: [1.; 4],
        link: Some(UiLinkId(9)),
    });
    f.world
        .set_component(f.text, ComponentDesc::Text(linked))
        .unwrap();
    for (object, texture, order) in [(f.leaf, 901, 2), (f.roots[1], 902, 1)] {
        f.world
            .add_component(
                object,
                ComponentDesc::Sprite(sorting_sprite(texture, order)),
            )
            .unwrap();
    }
    f
}

#[test]
fn grouped_world_text_and_sprite_keep_order_through_ui_appends() {
    let f = grouped_ui_fixture();
    let (ui, graphics) = full(&f.world, &f.fonts, SIZE).unwrap();
    let mut plan = extract_world(&f.world, SIZE).unwrap();
    append_graphics(&mut plan, &graphics).unwrap();
    append_ui_from(&mut plan, &ui, 100).unwrap();
    let position = |texture| {
        plan.quads
            .iter()
            .position(|quad| quad.texture == Some(texture))
            .unwrap()
    };
    assert!(
        position(100) < position(902),
        "world text escaped its group"
    );
    assert!(
        position(901) < position(902),
        "grouped sprite escaped its group"
    );
    let text_sort_key = ui
        .texts
        .iter()
        .find(|text| text.object == f.leaf)
        .unwrap()
        .sort_key
        .clone();
    assert!(
        ui.graphics
            .iter()
            .any(|row| { row.link.is_some() && row.graphic.sort_key == text_sort_key }),
        "underline escaped the text group"
    );
}

#[test]
fn appended_grouped_text_keeps_its_group_position() {
    let mut f = grouped_ui_fixture();
    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(crate::ui::Canvas {
                mode: crate::ui::CanvasMode::WorldSpace,
                sorting_order: 7,
                ..Default::default()
            }),
        )
        .unwrap();
    let (ui, graphics) = full(&f.world, &f.fonts, SIZE).unwrap();
    let mut plan = extract_world(&f.world, SIZE).unwrap();
    append_graphics(&mut plan, &graphics).unwrap();
    append_ui_from(&mut plan, &ui, 100).unwrap();
    let position = |texture| {
        plan.quads
            .iter()
            .position(|quad| quad.texture == Some(texture))
            .unwrap()
    };
    assert!(
        position(100) < position(902),
        "appended text should keep its group position before the ungrouped sprite"
    );
}

fn grouped_canvas_fixture() -> (Fixture, ComponentHandle, ObjectHandle) {
    use crate::ui::{Canvas, CanvasMode, TextSpan, UiLinkId};

    let mut f = fixture();
    f.world
        .set_component(
            f.canvases[0],
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::WorldSpace,
                ..Default::default()
            }),
        )
        .unwrap();
    let group = f
        .world
        .add_component(
            f.branches[0],
            ComponentDesc::SortingGroup(crate::SortingGroup::default()),
        )
        .unwrap();
    let mut linked = TextRun::new(f.font);
    linked.text = "AAA".into();
    linked.spans.push(TextSpan {
        range: 0..3,
        color: [1.; 4],
        link: Some(UiLinkId(7)),
    });
    f.world
        .set_component(f.text, ComponentDesc::Text(linked))
        .unwrap();
    let (moved, _) = object(&mut f.world, Some(f.roots[0]));
    f.world
        .add_component(moved, ComponentDesc::CanvasRenderer(renderer(mesh(false))))
        .unwrap();
    (f, group, moved)
}

fn graphic_key(
    prepared: &super::super::extraction_cache::PreparedUi,
    object: ObjectHandle,
) -> crate::DrawSortKey {
    prepared
        .graphics
        .iter()
        .find(|row| row.object == object)
        .unwrap()
        .sort_key
        .clone()
}

#[test]
fn sorting_group_changes_refresh_cached_world_canvas_rows() {
    let (mut f, group, moved) = grouped_canvas_fixture();
    let before = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let old_key = graphic_key(&before, moved);
    f.world
        .set_parent(moved, Some(f.branches[0]), ParentSpace::KeepLocal)
        .unwrap();
    let parented = prepare_with_counts(&mut f).0;
    equal(&mut f, SIZE);
    let group_key = graphic_key(&parented, moved);
    assert_ne!(group_key, old_key);
    let text = text_row(&parented, f.leaf);
    assert!(
        parented
            .plan
            .graphics
            .iter()
            .any(|row| { row.link.is_some() && row.graphic.sort_key == text.sort_key })
    );
    f.world
        .set_component(
            group,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: 8,
                ..Default::default()
            }),
        )
        .unwrap();
    let changed = prepare_with_counts(&mut f).0;
    equal(&mut f, SIZE);
    assert_ne!(graphic_key(&changed, moved), group_key);
    f.world.destroy_component(group).unwrap();
    let removed = prepare_with_counts(&mut f).0;
    equal(&mut f, SIZE);
    assert_ne!(graphic_key(&removed, moved), graphic_key(&changed, moved));
}

#[test]
fn real_host_input_changes_still_refresh_descendants() {
    let mut f = fixture();
    let group_host = f.leaf;
    let nested_canvas = f.branches[1];
    let (group_child, _) = text_leaf(&mut f, Some(group_host), "group child");
    let (canvas_child, _) = text_leaf(&mut f, Some(nested_canvas), "canvas child");
    let before = prepare(&mut f.world, &f.fonts, SIZE).unwrap();

    f.world
        .set_component(
            f.group,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.11,
                ..Default::default()
            }),
        )
        .unwrap();
    let (regrouped, refresh) = prepare_with_counts(&mut f);
    equal(&mut f, SIZE);
    assert_eq!(refresh, [0, 1, 0]);
    assert!(text_row(&regrouped, group_child).color[3] < text_row(&before, group_child).color[3]);

    f.world
        .set_component(
            f.canvases[3],
            ComponentDesc::Canvas(Canvas {
                override_sorting: true,
                sorting_order: 4,
                ..overlay()
            }),
        )
        .unwrap();
    let (resorted, refresh) = prepare_with_counts(&mut f);
    equal(&mut f, SIZE);
    assert_eq!(refresh, [0, 1, 0]);
    assert_ne!(text_row(&regrouped, canvas_child).sorting_order, 4);
    assert_eq!(text_row(&resorted, canvas_child).sorting_order, 4);

    f.world.set_layer(nested_canvas, 1).unwrap();
    let (_, refresh) = prepare_with_counts(&mut f);
    equal(&mut f, SIZE);
    assert_eq!(refresh, [0, 1, 0], "unclassified render change on a canvas");
}

fn prepare_with_counts(f: &mut Fixture) -> (Arc<PreparedUi>, [u64; 3]) {
    counts();
    let mut times = super::super::extraction_cache::PrepareTimes::default();
    let actual = f
        .world
        .with_ui_orders(|world, orders| {
            let screen = ScreenCamera::new(world);
            orders.prepare(
                world,
                Some(&mut times),
                &f.fonts,
                SIZE,
                screen.selected()?.map(|selected| selected.camera),
            )
        })
        .unwrap();
    let c = times.counts;
    (actual, [c.leaf_patches, c.whole_refreshes, c.fallbacks])
}

pub(super) fn text_row(
    prepared: &PreparedUi,
    object: ObjectHandle,
) -> &super::super::contribution::UiTextContribution {
    prepared
        .plan
        .texts
        .iter()
        .find(|row| row.object == object)
        .unwrap()
}

/// A text-only leaf under the first root canvas: no canvas, canvas group or renderer of its own,
/// so its edit cannot touch groups, clips or layout, and its rows are rebuilt alone.
#[test]
fn a_text_edit_rebuilds_only_that_objects_rows() {
    let mut f = fixture();
    let parent = f.roots[0];
    let (leaf, text) = text_leaf(&mut f, Some(parent), "AAA");
    let drawn = renderer(mesh(false));
    let graphic = f
        .world
        .add_component(leaf, ComponentDesc::CanvasRenderer(drawn))
        .unwrap();
    equal(&mut f, SIZE);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    let mut revised = TextRun::new(f.font);
    revised.text = "BBB".into();
    revised.color = [0.4, 0.5, 0.6, 0.7];
    f.world
        .set_component(text, ComponentDesc::Text(revised))
        .unwrap();
    let tinted = CanvasRenderer {
        color: [0.1, 0.2, 0.3, 0.4],
        clip_rect: Some([-17.7, -14.2, 41.8, 43.9]),
        geometry: Some(mesh(false)),
        ..Default::default()
    };
    f.world
        .set_component(graphic, ComponentDesc::CanvasRenderer(tinted))
        .unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert!(
        !work.keys().any(|(kind, _)| matches!(
            kind,
            Work::Groups | Work::Roots | Work::Topology | Work::Layout
        )),
        "a text-only edit rebuilt more than rows: {work:?}"
    );
    assert!(
        work.keys()
            .any(|(kind, root)| *kind == Work::Rows && *root == Some(f.roots[0])),
        "the text rows were not rebuilt: {work:?}"
    );
}

/// A text row finds its canvas on the canvas object, without walking the world's components.
#[test]
fn a_text_row_finds_its_canvas_without_a_world_scan() {
    let mut f = fixture();
    let root = f.roots[0];
    let (leaf, text) = text_leaf(&mut f, Some(root), "AAA");
    equal(&mut f, SIZE);
    let mut revised = TextRun::new(f.font);
    revised.text = "BBB".into();
    f.world
        .set_component(text, ComponentDesc::Text(revised))
        .unwrap();
    counts();
    let prepared = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(text_row(&prepared, leaf).object, leaf);
    assert!(
        !work.keys().any(|(kind, _)| *kind == Work::Arena),
        "a text row walked the world's components: {work:?}"
    );
}

/// A mesh never changes once built, so its triangles are paired into quads only once.
#[test]
fn a_mesh_pairs_its_quads_once() {
    for triangle in [false, true] {
        let geometry = mesh(triangle);
        let (first, second) = (geometry.quads(), geometry.quads());
        assert_eq!(first, second);
        assert!(!first.quads.is_empty());
        assert_eq!(
            first.quads.as_ptr(),
            second.quads.as_ptr(),
            "the quads were paired again"
        );
    }
}

/// A canvas group still rebuilds the groups of its partition.
#[test]
fn a_canvas_group_edit_still_rebuilds_groups() {
    let mut f = fixture();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    f.world
        .set_component(
            f.group,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.11,
                ..Default::default()
            }),
        )
        .unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert!(
        work.keys().any(|(kind, _)| *kind == Work::Groups),
        "a canvas group edit rebuilt no groups: {work:?}"
    );
}

/// A second prepare that changed nothing adds no work counters and keeps the retained output
/// equal, so assemble reuses unchanged partitions without rebuilding them.
#[test]
fn a_second_prepare_adds_no_work_and_keeps_the_retained_output() {
    let mut f = fixture();
    let first = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    let second = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    assert!(counts().is_empty(), "an unchanged prepare rebuilt UI");
    assert_eq!(first.plan, second.plan);
    assert_eq!(*first.presentation, *second.presentation);
    assert_eq!(first.graphics, second.graphics);
}

/// Several leaf edits in one prepare, including rows that appear and disappear, patch the rows
/// of each leaf and still equal the full walk.
#[test]
fn patched_rows_match_the_full_walk_after_leaf_edits() {
    let mut f = fixture();
    let parent = f.roots[0];
    let (first, first_text) = text_leaf(&mut f, Some(parent), "one");
    let (second, second_text) = text_leaf(&mut f, Some(parent), "two");
    let graphic = f
        .world
        .add_component(second, ComponentDesc::CanvasRenderer(renderer(mesh(false))))
        .unwrap();
    equal(&mut f, SIZE);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    counts();
    let text = |f: &Fixture, words: &str, enabled: bool| {
        let mut run = TextRun::new(f.font);
        run.text = words.into();
        run.enabled = enabled;
        ComponentDesc::Text(run)
    };
    let edits = [
        (first_text, text(&f, "three", true)),
        (second_text, text(&f, "four", true)),
        (second_text, text(&f, "", true)),
        (first_text, text(&f, "five", true)),
    ];
    for (handle, desc) in edits {
        f.world.set_component(handle, desc).unwrap();
        f.world
            .set_component(
                graphic,
                ComponentDesc::CanvasRenderer(CanvasRenderer {
                    clip_rect: Some([1., 2., 30., 40.]),
                    ..renderer(mesh(false))
                }),
            )
            .unwrap();
        equal(&mut f, SIZE);
    }
    let work = counts();
    assert!(
        !work.keys().any(|(kind, root)| root.is_some()
            && matches!(
                kind,
                Work::Groups | Work::Roots | Work::Topology | Work::Layout
            )),
        "leaf edits rebuilt more than rows: {work:?}"
    );
    // An enabled flag is not a leaf edit: it rebuilds the partition and still matches.
    for enabled in [false, true] {
        f.world
            .set_component(first_text, text(&f, "five", enabled))
            .unwrap();
        equal(&mut f, SIZE);
    }
    let _ = first;
}

pub(super) fn text_leaf(
    f: &mut Fixture,
    parent: Option<ObjectHandle>,
    text: &str,
) -> (ObjectHandle, ComponentHandle) {
    let (object, _) = object(&mut f.world, parent);
    let mut run = TextRun::new(f.font);
    run.text = text.into();
    run.color = [0.4, 0.5, 0.6, 0.7];
    let handle = f
        .world
        .add_component(object, ComponentDesc::Text(run))
        .unwrap();
    (object, handle)
}

#[test]
fn cached_and_full_extraction_keep_pop_materials_in_sync_after_edits() {
    let mut f = fixture();
    let shader = f
        .world
        .create_shader(WorldShader {
            name: "pop-patch".into(),
            source: Some(ShaderSource {
                file: "pop-patch.assets".into(),
                path_id: 1,
            }),
        })
        .unwrap();
    let [push, first, second] = [(); 3].map(|()| f.world.create_material(shader).unwrap());
    let handle = f.renderers[0];
    let with_pop = |pop: Option<_>| {
        ComponentDesc::CanvasRenderer(CanvasRenderer {
            material_count: 1,
            world_material: Some(push),
            pop_material_count: u32::from(pop.is_some()),
            pop_world_material: pop,
            ..renderer(mesh(false))
        })
    };
    let has_pop = |f: &mut Fixture, material| {
        prepare(&mut f.world, &f.fonts, SIZE)
            .unwrap()
            .presentation
            .draws
            .iter()
            .any(|draw| {
                draw.material
                    .is_some_and(|draw_material| draw_material.id == material)
            })
    };

    f.world
        .set_component(handle, with_pop(Some(first)))
        .unwrap();
    equal(&mut f, SIZE);
    assert!(
        has_pop(&mut f, first),
        "pop draw appears after adding its material"
    );
    f.world
        .set_component(handle, with_pop(Some(second)))
        .unwrap();
    equal(&mut f, SIZE);
    assert!(
        has_pop(&mut f, second),
        "edited pop draw uses the new material"
    );
    assert!(!has_pop(&mut f, first), "the old pop material is gone");
    f.world.set_component(handle, with_pop(None)).unwrap();
    equal(&mut f, SIZE);
    assert!(
        !has_pop(&mut f, second),
        "pop draw disappears after removing its material"
    );
}

/// `N` materials of one game shader, so their draws keep a material.
pub(super) fn game_materials<const N: usize>(f: &mut Fixture) -> [MaterialId; N] {
    let shader = f
        .world
        .create_shader(WorldShader {
            name: "mask".into(),
            source: Some(ShaderSource {
                file: "mask.assets".into(),
                path_id: 1,
            }),
        })
        .unwrap();
    [(); N].map(|()| f.world.create_material(shader).unwrap())
}

pub(super) fn masked(push: MaterialId, pop: Option<MaterialId>) -> CanvasRenderer {
    CanvasRenderer {
        material_count: 1,
        world_material: Some(push),
        pop_material_count: u32::from(pop.is_some()),
        pop_world_material: pop,
        ..renderer(mesh(false))
    }
}

pub(super) fn drawn_leaf(
    f: &mut Fixture,
    parent: ObjectHandle,
    renderer: CanvasRenderer,
) -> (ObjectHandle, ComponentHandle) {
    let (node, _) = object(&mut f.world, Some(parent));
    let handle = f
        .world
        .add_component(node, ComponentDesc::CanvasRenderer(renderer))
        .unwrap();
    (node, handle)
}

pub(super) fn new_root(f: &mut Fixture) -> ObjectHandle {
    let (root, _) = object(&mut f.world, None);
    canvas(&mut f.world, root);
    root
}

fn material_rows(rows: &[UiGraphicContribution]) -> Vec<MaterialId> {
    rows.iter()
        .filter_map(|row| row.graphic.material.map(|material| material.id))
        .collect()
}

#[test]
fn cached_rows_of_nested_masks_match_the_full_walk() {
    let mut f = fixture();
    let [outer_push, outer_pop, inner_push, inner_pop, child] = game_materials(&mut f);
    let root = new_root(&mut f);
    let (outer, _) = drawn_leaf(&mut f, root, masked(outer_push, Some(outer_pop)));
    let (inner, _) = drawn_leaf(&mut f, outer, masked(inner_push, Some(inner_pop)));
    drawn_leaf(&mut f, inner, masked(child, None));

    let cached = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let (plan, graphics) = full(&f.world, &f.fonts, SIZE).unwrap();

    assert_eq!(
        material_rows(&cached.plan.graphics),
        [outer_push, inner_push, child, inner_pop, outer_pop],
        "cached rows hold each pop once, inner first"
    );
    assert_eq!(cached.plan.graphics, plan.graphics);
    let legacy: Vec<_> = cached
        .graphics
        .iter()
        .filter_map(|graphic| graphic.material.map(|material| material.id))
        .collect();
    assert!(
        !legacy.contains(&inner_pop) && !legacy.contains(&outer_pop),
        "the cached legacy list holds no pop: {legacy:?}"
    );
    assert_eq!(cached.graphics, graphics);
}

/// Edits only the mask's renderer after a first prepare, so its rows are patched in place.
fn patched_mask_matches_the_full_walk(with_child: bool) {
    let mut f = fixture();
    let [push, pop, next_pop, child] = game_materials(&mut f);
    let root = new_root(&mut f);
    let (mask, handle) = drawn_leaf(&mut f, root, masked(push, Some(pop)));
    let mut expected = vec![push];
    if with_child {
        drawn_leaf(&mut f, mask, masked(child, None));
        expected.push(child);
    }
    expected.push(next_pop);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let tinted = CanvasRenderer {
        color: [0.1, 0.2, 0.3, 0.4],
        ..masked(push, Some(next_pop))
    };
    f.world
        .set_component(handle, ComponentDesc::CanvasRenderer(tinted))
        .unwrap();

    let (patched, refresh) = prepare_with_counts(&mut f);
    let (plan, _) = full(&f.world, &f.fonts, SIZE).unwrap();

    assert_eq!(refresh, [1, 0, 0], "the mask's rows are patched");
    assert_eq!(
        material_rows(&patched.plan.graphics),
        expected,
        "the patched rows hold the mask's current push and pop"
    );
    assert_eq!(patched.plan.graphics, plan.graphics);
}

#[test]
fn a_patched_mask_with_a_child_matches_the_full_walk() {
    patched_mask_matches_the_full_walk(true);
}

#[test]
fn a_patched_mask_without_children_matches_the_full_walk() {
    patched_mask_matches_the_full_walk(false);
}
