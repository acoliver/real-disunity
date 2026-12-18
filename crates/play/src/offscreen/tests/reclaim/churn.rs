//! What the report says about storage given back and then needed again: the textures uploaded
//! again after a reclaim gave them back, and the reclaims that waited for the GPU.

use super::*;

/// Room for one stored texture beside the base, with a second of a different identity to push
/// the first out.
fn one_texture_room() -> (Room, u64) {
    let base = base_bytes();
    (Room::new(base + TEXTURE_BYTES + 1024), base)
}

#[test]
fn a_texture_given_back_and_named_again_is_counted_once_with_its_bytes() {
    let (mut room, _) = one_texture_room();
    let first = room.adapt(&naming(&[A], 4));
    assert_eq!(first.reclaimed.reuploaded_textures, 0, "a fresh identity");
    let second = room.adapt(&naming(&[B], 4));
    assert_eq!(second.reclaimed.textures, 1);
    assert_eq!(second.reclaimed.reuploaded_textures, 0, "B was never held");

    // A was given back for B, and this snapshot names it again, which gives B back for it.
    let third = room.adapt(&naming(&[A], 4));
    assert_eq!(over_budget(&third), 0, "{:?}", third.causes);
    assert_eq!(
        (
            third.reclaimed.reuploaded_textures,
            third.reclaimed.reuploaded_meshes,
            third.reclaimed.reuploaded_bytes
        ),
        (1, 0, TEXTURE_BYTES)
    );

    // A is held now: naming it again uploads nothing, so it is not counted a second time.
    let fourth = room.adapt(&naming(&[A], 4));
    assert_eq!(fourth.reclaimed.reuploaded_textures, 0);
    assert_eq!(fourth.reclaimed.reuploaded_bytes, 0);
}

#[test]
fn a_texture_given_back_and_never_named_again_is_not_counted() {
    let (mut room, _) = one_texture_room();
    room.adapt(&naming(&[A], 4));
    let mut total = Reclaimed::default();
    for _ in 0..3 {
        total.add(room.adapt(&naming(&[B], 4)).reclaimed);
    }
    assert_eq!(total.textures, 1, "A was given back for B");
    assert_eq!(total.reuploaded_textures, 0);
    assert_eq!(total.reuploaded_bytes, 0);
}

#[test]
fn a_texture_given_back_twice_is_counted_each_time_it_comes_back() {
    let (mut room, _) = one_texture_room();
    let mut total = Reclaimed::default();
    for named in [A, B, A, B, A] {
        total.add(room.adapt(&naming(&[named], 4)).reclaimed);
    }
    // A, B, A, B, A: the last three uploads each follow a reclaim of the same identity.
    assert_eq!(total.textures, 4);
    assert_eq!(total.reuploaded_textures, 3);
    assert_eq!(total.reuploaded_bytes, 3 * TEXTURE_BYTES);
}

#[test]
fn only_a_reclaim_that_waits_for_the_gpu_is_counted_as_waiting() {
    let (mut room, _) = one_texture_room();
    let first = room.adapt(&naming(&[A], 4));
    assert_eq!(first.reclaimed.waits, 0, "nothing was reclaimed");
    let second = room.adapt(&naming(&[B], 4));
    assert_eq!(second.reclaimed.textures, 1);
    assert_eq!(second.reclaimed.waits, 1);

    let base = base_bytes();
    let mut viewer = Room::new(base + TEXTURE_BYTES + 8192);
    viewer.submit_for_viewer(&blitting_from(A, 4));
    viewer.finish_gpu();
    let next = viewer.adapt_for_viewer(&naming(&[B], 4)).report;
    assert_eq!(next.reclaimed.textures, 1);
    assert_eq!(next.reclaimed.waits, 0, "the viewer's reclaim only polls");
}
