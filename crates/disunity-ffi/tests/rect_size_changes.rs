use std::ptr::null_mut;

use worldrunner_disunity_ffi::{abi::*, ui::*};

#[test]
fn a_short_copy_keeps_the_snapshot_and_later_writes_wait_for_the_next_take() {
    let (mut world, mut owner, mut rect) = (0, 0, 0);
    let (mut count, mut row) = (0, DisunityRectSizeChange::default());
    unsafe {
        assert_eq!(disunity_world_create(&mut world).code, 0);
        assert_eq!(disunity_gameobject_create(world, &mut owner).code, 0);
        assert_eq!(disunity_ui_create(world, owner, 0, 0, &mut rect).code, 0);
        assert_eq!(disunity_ui_watch_rect_size(world, owner, 1).code, 0);
        let mut layout = DisunityRect::default();
        assert_eq!(disunity_rect_read(world, rect, &mut layout).code, 0);
        layout.size_x = 20.;
        layout.size_y = 10.;
        assert_eq!(disunity_rect_write(world, rect, &raw const layout).code, 0);
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, null_mut(), 0, &mut count).code,
            0
        );
        assert_eq!(count, 1);
        layout.size_x = 30.;
        assert_eq!(disunity_rect_write(world, rect, &raw const layout).code, 0);
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, &mut row, 0, &mut count).code,
            2
        );
        assert_eq!(count, 1);
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, &mut row, 1, &mut count).code,
            0
        );
        assert_eq!(
            (count, row.owner, row.width, row.height),
            (1, owner, 20., 10.)
        );
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, null_mut(), 0, &mut count).code,
            0
        );
        assert_eq!(count, 1);
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, &mut row, 1, &mut count).code,
            0
        );
        assert_eq!(
            (count, row.owner, row.width, row.height),
            (1, owner, 30., 10.)
        );
        assert_eq!(disunity_ui_watch_rect_size(world, owner, 0).code, 0);
        layout.size_x = 40.;
        assert_eq!(disunity_rect_write(world, rect, &raw const layout).code, 0);
        assert_eq!(
            disunity_ui_take_rect_size_changes(world, 640, 480, null_mut(), 0, &mut count).code,
            0
        );
        assert_eq!(count, 0);
        assert_eq!(disunity_world_destroy(world).code, 0);
    }
}
