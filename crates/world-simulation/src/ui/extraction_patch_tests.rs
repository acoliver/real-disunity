//! Row patching for edits of leaf objects: the retained output equals the full walk and
//! rebuilds no more than the rows.
use super::*;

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
    assert_eq!(work, [((Work::Rows, Some(f.roots[0])), 2)].into());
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

fn text_row(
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

fn text_leaf(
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
    let first = f.world.create_material(shader).unwrap();
    let second = f.world.create_material(shader).unwrap();
    let handle = f
        .world
        .add_component(
            f.leaf,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                pop_world_material: Some(first),
                ..renderer(mesh(false))
            }),
        )
        .unwrap();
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

    equal(&mut f, SIZE);
    assert!(
        has_pop(&mut f, first),
        "pop draw appears after adding its material"
    );
    f.world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                pop_world_material: Some(second),
                ..renderer(mesh(false))
            }),
        )
        .unwrap();
    equal(&mut f, SIZE);
    assert!(
        has_pop(&mut f, second),
        "edited pop draw uses the new material"
    );
    f.world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                ..renderer(mesh(false))
            }),
        )
        .unwrap();
    equal(&mut f, SIZE);
    assert!(
        !has_pop(&mut f, second),
        "pop draw disappears after removing its material"
    );
}
