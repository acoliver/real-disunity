use super::operation_admit_memo_tests::{admit, noop_rig};
use super::*;

#[test]
fn cloning_draw_operation_shares_four_lists_and_isolates_copy_on_write_edits() {
    let mut rig = noop_rig();
    let original = rig.chain(1, 2).remove(0);
    let mut clone = original.clone();
    let TypedWork::Draws {
        pass: kept,
        draws: kept_draws,
    } = &original.work
    else {
        unreachable!()
    };
    let TypedWork::Draws {
        pass: cloned,
        draws: cloned_draws,
    } = &clone.work
    else {
        unreachable!()
    };
    assert_eq!(original.textures.as_ptr(), clone.textures.as_ptr());
    assert_eq!(original.buffers.as_ptr(), clone.buffers.as_ptr());
    assert_eq!(kept.uses.as_ptr(), cloned.uses.as_ptr());
    assert_eq!(kept_draws.as_ptr(), cloned_draws.as_ptr());

    std::sync::Arc::make_mut(&mut clone.textures).clear();
    std::sync::Arc::make_mut(&mut clone.buffers).clear();
    let TypedWork::Draws { pass, draws } = &mut clone.work else {
        unreachable!()
    };
    std::sync::Arc::make_mut(&mut pass.uses).clear();
    std::sync::Arc::make_mut(draws).clear();
    assert!(!original.textures.is_empty());
    assert!(!original.buffers.is_empty());
    let TypedWork::Draws { pass, draws } = &original.work else {
        unreachable!()
    };
    assert!(!pass.uses.is_empty());
    assert!(!draws.is_empty());
}

#[test]
fn equal_lists_in_distinct_allocations_still_validate_and_changed_lists_miss_memo() {
    let mut rig = noop_rig();
    let operations = rig.chain(1, 2);
    let (result, _) = admit(&rig, operations.clone());
    result.unwrap();
    let (result, _) = admit(&rig, operations.clone());
    result.unwrap();

    let mut separate = operations[0].clone();
    separate.textures = separate.textures.iter().cloned().collect::<Vec<_>>().into();
    separate.buffers = separate.buffers.iter().cloned().collect::<Vec<_>>().into();
    let (result, stats) = admit(&rig, vec![separate]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 0);
}
