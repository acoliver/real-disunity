//! What admitting an operation again costs when the same stored operation, cloned, is admitted
//! against the same resources. A noop device is enough: the counts show which checks ran.
use super::*;
use crate::contracts::encode_stats::{self, EncodeStats};
use crate::contracts::{BufferUse, ResourceLifetime, ResourceUse, Semantic, TextureRange};
use crate::operations_draw_test_support::{Rig, geometry, quad, reads};
use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};

fn noop_rig() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::with_device(device, queue)
}

/// Admits `operations` against `registry` and returns the result and what the admission did.
fn admit_in(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    operations: Vec<TypedOperation>,
) -> (Result<(), ContractError>, EncodeStats) {
    encode_stats::take();
    let result = registry.compile_operations(device, operations).map(|_| ());
    (result, encode_stats::take())
}

fn admit(rig: &Rig, operations: Vec<TypedOperation>) -> (Result<(), ContractError>, EncodeStats) {
    admit_in(&rig.registry, &rig.device, operations)
}

/// Admits `operations` twice, which is what a recording takes to remember them, and checks that
/// both admissions checked every operation in full.
fn settle(rig: &Rig, operations: &[TypedOperation]) {
    for _ in 0..2 {
        let (result, stats) = admit(rig, operations.to_vec());
        result.unwrap();
        assert_eq!(stats.operations_validated, operations.len());
        assert_eq!(stats.operations_reused, 0);
    }
}

fn refused_for_producer(result: Result<(), ContractError>) -> bool {
    matches!(
        result,
        Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::Producer(_))
    )
}

fn draws_of(operation: &mut TypedOperation) -> &mut Vec<crate::contracts::CheckedDraw> {
    let TypedWork::Draws { draws, .. } = &mut operation.work else {
        unreachable!();
    };
    draws
}

fn pass_of(operation: &mut TypedOperation) -> &mut RasterPass {
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        unreachable!();
    };
    pass
}

#[test]
fn admitting_the_same_cloned_operations_again_skips_their_own_checks_and_advances_versions() {
    let mut rig = noop_rig();
    let operations = rig.chain(3, 2);

    // An operation admitted once may be authored again next update, so a recording is
    // remembered on its second admission and used from its third.
    let (first, stats) = admit(&rig, operations.clone());
    first.unwrap();
    assert_eq!(stats.draws_validated, 6);
    let (second, stats) = admit(&rig, operations.clone());
    second.unwrap();
    assert_eq!(
        stats.operations_validated, 3,
        "the second admission is in full"
    );
    assert_eq!(stats.operations_reused, 0);

    // Operations 1 and 2 load the version their predecessor wrote. Admitting them again only
    // passes if each admission still moves the version cells past its writes.
    let (third, stats) = admit(&rig, operations.clone());
    third.unwrap();
    assert_eq!(stats.operations_validated, 0);
    assert_eq!(stats.operations_reused, 3);
    assert_eq!(stats.draws_validated, 0);
}

#[test]
fn a_memoized_operation_is_still_refused_when_the_version_it_reads_is_not_current() {
    let mut rig = noop_rig();
    let operations = rig.chain(3, 2);
    settle(&rig, &operations);

    // Operation 1 loads version 1, but nothing wrote it in this list.
    let (result, stats) = admit(&rig, vec![operations[1].clone()]);
    assert!(refused_for_producer(result));
    assert_eq!(
        stats.operations_validated, 0,
        "refused on the memoized path"
    );

    // Operation 2 loads version 2, and the list moved the target past it.
    let (result, _) = admit(&rig, vec![operations[0].clone(), operations[2].clone()]);
    assert!(refused_for_producer(result));
}

#[test]
fn a_changed_target_allocation_key_checks_the_operation_in_full() {
    let mut rig = noop_rig();
    let operations = rig.chain(1, 2);
    settle(&rig, &operations);

    let recreated = rig.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("recreated target"),
        size: rig.target.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: rig.target.format(),
        usage: rig.target.usage(),
        view_formats: &[],
    });
    let old = rig.target_view.allocation();
    let key = rig.registry.replace(old, &recreated).unwrap();
    let view = rig
        .registry
        .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
        .unwrap();

    let mut moved = operations[0].clone();
    pass_of(&mut moved).colors[0].as_mut().unwrap().view = view;
    let (result, stats) = admit(&rig, vec![moved.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 0);

    // The operation with the replaced target is refused as stale by the kept view check.
    let (result, _) = admit(&rig, operations);
    assert!(result.is_err());

    let (result, stats) = admit(&rig, vec![moved]);
    result.unwrap();
    assert_eq!(
        stats.operations_reused, 1,
        "the new key is memoized in turn"
    );
}

#[test]
fn a_changed_buffer_allocation_key_checks_the_operation_in_full() {
    let mut rig = noop_rig();
    let operations = rig.chain(1, 2);
    settle(&rig, &operations);

    let grown = rig.vertices(&[quad([-1.0, 1.0]), quad([-1.0, 1.0])].concat());
    let draw = rig
        .draw("fs_plain", Vec::new(), geometry(grown.clone()))
        .unwrap();
    let mut regrown = operations[0].clone();
    *draws_of(&mut regrown) = vec![draw; 2];
    regrown.buffers = reads(&[], &[&grown]);
    let (result, stats) = admit(&rig, vec![regrown]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 0);
}

#[test]
fn an_edit_that_would_hazard_is_not_memoized_because_the_declared_uses_changed() {
    let mut rig = noop_rig();
    let operations = rig.chain(1, 2);
    settle(&rig, &operations);

    // The clone shares the stored operation's memo, but samples the target it renders to.
    let mut hazard = operations[0].clone();
    let sampled = rig
        .registry
        .view(
            rig.target_view.allocation(),
            TextureRange::single(0, 0, wgpu::TextureAspect::All),
            1,
        )
        .unwrap();
    pass_of(&mut hazard).uses.push(ResourceUse::read(
        sampled,
        crate::contracts::UseKind::Sampled,
    ));
    let (result, stats) = admit(&rig, vec![hazard]);
    assert!(result.is_err(), "the in-pass hazard is found");
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 0);

    let mut write = operations[0].clone();
    let view = write.buffers[0].view.clone();
    write.buffers.push(BufferUse::write(
        view,
        crate::contracts::BufferUseKind::Vertex,
    ));
    let (result, stats) = admit(&rig, vec![write]);
    assert!(result.is_err(), "the buffer hazard is found");
    assert_eq!(stats.operations_reused, 0);
}

#[test]
fn a_different_lease_owner_checks_the_operation_in_full() {
    let mut rig = noop_rig();
    let operations = rig.chain(1, 2);
    let vertex = operations[0].buffers[0].view.clone();
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let first_owner = FrameOwner::new((), &authority);
    let second_owner = FrameOwner::new((), &authority);
    let keys = rig.registry.finish_imports();

    let under = |owner: &FrameOwner<()>| {
        let mut registry = ResourceRegistry::reusing_import_keys(keys.clone());
        let key = registry
            .import_leased(&rig.target, &owner.lease(), Semantic::Unspecified, None)
            .unwrap();
        registry
            .import_buffer(vertex.buffer(), ResourceLifetime::ImportedReadOnly, Some(0))
            .unwrap();
        let view = registry
            .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
            .unwrap();
        let mut operation = operations[0].clone();
        pass_of(&mut operation).colors[0].as_mut().unwrap().view = view;
        (registry, operation)
    };
    let (first, first_operation) = under(&first_owner);
    let (second, second_operation) = under(&second_owner);

    for _ in 0..2 {
        let (result, stats) = admit_in(&first, &rig.device, vec![first_operation.clone()]);
        result.unwrap();
        assert_eq!(stats.operations_validated, 1);
    }
    let (result, stats) = admit_in(&first, &rig.device, vec![first_operation]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 0, "the same owner is memoized");

    // Same allocation keys, versions and ranges; only the owner of the frame differs.
    let (result, stats) = admit_in(&second, &rig.device, vec![second_operation]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 0);
}

#[test]
fn each_full_check_of_a_draw_operation_says_why_its_memo_did_not_apply() {
    let mut rig = noop_rig();
    let operations = rig.chain(3, 2);

    let (result, stats) = admit(&rig, operations.clone());
    result.unwrap();
    assert_eq!(
        (
            stats.draw_ops_fresh,
            stats.draw_ops_unremembered,
            stats.draw_ops_changed
        ),
        (3, 0, 0),
        "a recording admitted for the first time"
    );
    let (result, stats) = admit(&rig, operations.clone());
    result.unwrap();
    assert_eq!(
        (
            stats.draw_ops_fresh,
            stats.draw_ops_unremembered,
            stats.draw_ops_changed
        ),
        (0, 3, 0),
        "admitted once before, so nothing is remembered yet"
    );
    let (result, stats) = admit(&rig, operations.clone());
    result.unwrap();
    assert_eq!(
        (
            stats.draw_ops_fresh,
            stats.draw_ops_unremembered,
            stats.draw_ops_changed
        ),
        (0, 0, 0)
    );
    assert_eq!(stats.operations_reused, 3);

    let mut changed = operations[0].clone();
    draws_of(&mut changed).pop();
    let (result, stats) = admit(&rig, vec![changed]);
    result.unwrap();
    assert_eq!(
        (
            stats.draw_ops_fresh,
            stats.draw_ops_unremembered,
            stats.draw_ops_changed
        ),
        (0, 0, 1),
        "the remembered operation differs from this one"
    );
}

/// What render-program does each update: a new operation for each pass that carries the kept
/// recording of the operation with the same id.
fn authored_again(operation: &TypedOperation) -> TypedOperation {
    let mut again = TypedOperation::new(operation.id, operation.work.clone());
    again.textures.clone_from(&operation.textures);
    again.buffers.clone_from(&operation.buffers);
    again.recording = operation.recording.clone();
    again
}

#[test]
fn operations_authored_again_with_their_kept_recording_are_memoized_and_still_refused_when_stale() {
    let mut rig = noop_rig();
    let operations = rig.chain(3, 2);
    for _ in 0..2 {
        let again: Vec<_> = operations.iter().map(authored_again).collect();
        let (result, stats) = admit(&rig, again);
        result.unwrap();
        assert_eq!(stats.operations_validated, 3);
    }
    let again: Vec<_> = operations.iter().map(authored_again).collect();
    let (result, stats) = admit(&rig, again);
    result.unwrap();
    assert_eq!(stats.operations_reused, 3);
    assert_eq!(stats.draw_ops_fresh, 0);

    let stale = vec![authored_again(&operations[1])];
    let (result, stats) = admit(&rig, stale);
    assert!(refused_for_producer(result));
    assert_eq!(
        stats.operations_validated, 0,
        "refused on the memoized path"
    );

    let mut edited = authored_again(&operations[0]);
    draws_of(&mut edited).pop();
    let (result, stats) = admit(&rig, vec![edited]);
    result.unwrap();
    assert_eq!(stats.draw_ops_changed, 1);
    assert_eq!(stats.operations_reused, 0);
}
