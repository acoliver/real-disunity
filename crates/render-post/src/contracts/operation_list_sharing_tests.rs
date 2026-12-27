use super::operation_admit_memo_tests::{admit, noop_rig};
use super::*;

#[test]
fn cloning_draw_operation_shares_four_lists_and_isolates_copy_on_write_edits() {
    let mut rig = noop_rig();
    let mut original = rig.chain(1, 2).remove(0);
    let usage = ResourceUse::read(rig.target_view.clone(), UseKind::Sampled);
    std::sync::Arc::make_mut(&mut original.textures).push(usage.clone());
    let TypedWork::Draws { pass, .. } = &mut original.work else {
        unreachable!()
    };
    std::sync::Arc::make_mut(&mut pass.uses).push(usage);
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
fn equal_lists_in_distinct_allocations_are_admitted_with_their_version_chain() {
    let mut rig = noop_rig();
    let operations = rig.chain(2, 2);
    for _ in 0..2 {
        let (result, _) = admit(&rig, operations.clone());
        result.unwrap();
    }

    let separate: Vec<_> = operations.iter().cloned().map(reallocate_lists).collect();
    let (result, stats) = admit(&rig, separate);
    result.unwrap();
    assert_eq!(stats.operations_validated, 0);
    assert_eq!(stats.operations_reused, 2);
}

fn reallocate_lists(mut operation: TypedOperation) -> TypedOperation {
    operation.textures = std::sync::Arc::new((*operation.textures).clone());
    operation.buffers = std::sync::Arc::new((*operation.buffers).clone());
    let TypedWork::Draws { pass, draws } = &mut operation.work else {
        unreachable!();
    };
    pass.uses = std::sync::Arc::new((*pass.uses).clone());
    *draws = std::sync::Arc::new((**draws).clone());
    operation
}
