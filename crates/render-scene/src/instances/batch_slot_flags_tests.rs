use super::*;

fn object(shadow_only: bool, casts_shadow: bool) -> SceneObject {
    SceneObject::new(
        SceneTransform::IDENTITY,
        worldrunner_render_plan::MeshHandle::from_raw(0),
        worldrunner_render_plan::MaterialHandle::from_raw(0),
    )
    .with_shadow_only(shadow_only)
    .with_casts_shadow(casts_shadow)
}

fn expected(object: SceneObject, visible: bool) -> u8 {
    u8::from(visible && !object.shadow_only()) | (u8::from(visible && object.casts_shadow()) << 1)
}

fn assert_flags(batch: &InstanceBatch) {
    let expected_flags: Vec<_> = batch
        .placements
        .iter()
        .map(|placement| placement.map_or(0, |(object, visible)| expected(object, visible)))
        .collect();
    assert_eq!(batch.draw_flags, expected_flags);
    assert_eq!(
        batch.view_flags,
        expected_flags
            .iter()
            .copied()
            .fold(0, |union, flags| union | flags)
    );
}

#[test]
fn slot_flags_and_union_follow_randomized_batch_edits_and_reuse() {
    let mut batch = InstanceBatch::default();
    let mut live = Vec::new();
    let mut state = 0x91e1_0da5u32;
    for _ in 0..400 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        match state % 5 {
            0 if !live.is_empty() => {
                let index = state as usize % live.len();
                let slot = live.swap_remove(index);
                batch.remove(slot);
            }
            1 if !live.is_empty() => {
                let slot = live[state as usize % live.len()];
                batch.set_visible(slot, state & 0x100 != 0);
            }
            2 if !live.is_empty() => {
                let slot = live[state as usize % live.len()];
                batch.set_object(slot, object(state & 0x200 != 0, state & 0x400 != 0));
            }
            _ => live.push(batch.add(
                object(state & 0x200 != 0, state & 0x400 != 0),
                state & 0x100 != 0,
            )),
        }
        assert_flags(&batch);
    }
}

#[test]
fn removing_or_hiding_last_flag_clears_union_and_adding_sets_it() {
    let mut batch = InstanceBatch::default();
    let slot = batch.add(object(false, false), true);
    assert_eq!(batch.view_flags & 1, 1);
    batch.set_visible(slot, false);
    assert_eq!(batch.view_flags & 1, 0);
    batch.set_visible(slot, true);
    assert_eq!(batch.view_flags & 1, 1);
    batch.remove(slot);
    assert_eq!(batch.view_flags & 1, 0);
    assert_eq!(batch.draw_flags[slot], 0);
}
