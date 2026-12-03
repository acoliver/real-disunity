use super::overlay_role_slots;

#[test]
fn owner_snapshot_requires_the_middle_draw_to_use_the_installed_layer_slot() {
    assert_eq!(
        overlay_role_slots(&[None, Some(4), None], 4),
        Some([0, 1, 2])
    );
    assert_eq!(overlay_role_slots(&[None, Some(3), None], 4), None);
    assert_eq!(overlay_role_slots(&[Some(4), Some(4), None], 4), None);
    assert_eq!(overlay_role_slots(&[None, Some(4), Some(4)], 4), None);
    assert_eq!(overlay_role_slots(&[None, Some(4)], 4), None);
}
