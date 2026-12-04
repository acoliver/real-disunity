use super::*;

#[test]
fn affine_objects_are_drawn_in_the_first_frame() {
    let mut tables = SceneTables::new().unwrap();
    let mut stretch = at(0., 0., 0.);
    stretch[0] = 2.0;
    stretch[10] = 3.0;
    let mut mirror = at(1., 0., 0.);
    mirror[0] = -1.0;
    let mut shear = at(2., 0., 0.);
    shear[4] = 0.25;
    let views = [
        object(7, 100, stretch),
        object(8, 100, mirror),
        object(9, 100, shear),
    ];
    let first = update(&mut tables, &views, &content(&[100]));
    assert_eq!(adds(&first).len(), 3);
    assert!(first.skipped.is_empty());
}
