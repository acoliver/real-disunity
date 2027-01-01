use super::*;

fn moved_rect(world: &mut World, rect: ComponentHandle, x: f32) {
    let mut value = match world.component(rect).unwrap().desc.clone() {
        ComponentDesc::RectTransform(value) => value,
        _ => unreachable!(),
    };
    value.anchored_position.x = x;
    world
        .set_component(rect, ComponentDesc::RectTransform(value))
        .unwrap();
}

fn moved_transform(world: &mut World, object: ObjectHandle, x: f32) {
    world
        .set_local_transform(
            object,
            crate::LocalTransform {
                translation: glam::Vec3::new(x, 3., 0.),
                ..Default::default()
            },
        )
        .unwrap();
}

fn row_components(work: &BTreeMap<(Work, Option<ObjectHandle>), usize>) -> usize {
    work.iter()
        .filter(|((kind, _), _)| *kind == Work::RowComponent)
        .map(|(_, count)| count)
        .sum()
}

#[test]
fn moving_one_leaf_rebuilds_only_its_row_components() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let root = f.roots[0];
    let own_rows = f.world.owned_components(&[f.leaf]).len();
    counts();
    moved_rect(&mut f.world, f.rect, 7.);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(row_components(&work), own_rows, "row work: {work:?}");
    assert!(!work.contains_key(&(Work::Rows, Some(root))), "full row walk: {work:?}");
}

#[test]
fn rect_change_combined_with_text_change_rebuilds_the_partition() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let all_rows = f.world.owned_components(&[f.roots[0]]).len();
    counts();
    moved_rect(&mut f.world, f.rect, 7.);
    let mut run = TextRun::new(f.font);
    run.text = "BBB".into();
    f.world.set_component(f.text, ComponentDesc::Text(run)).unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(row_components(&work), all_rows, "row work: {work:?}");
    assert!(work.contains_key(&(Work::Rows, Some(f.roots[0]))));
}

#[test]
fn moving_root_canvas_rebuilds_every_partition_row() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let all_rows = f.world.owned_components(&[f.roots[0]]).len();
    counts();
    moved_transform(&mut f.world, f.roots[0], 7.);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(row_components(&work), all_rows, "row work: {work:?}");
}
