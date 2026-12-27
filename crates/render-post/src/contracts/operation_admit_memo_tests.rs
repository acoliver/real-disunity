//! What admitting an operation again costs when the same stored operation, cloned, is admitted
//! against the same resources. A noop device is enough: the counts show which checks ran.
#[path = "mixed_packet_tests.rs"]
mod mixed_packet_tests;

use super::*;
use crate::AttachmentLoad;
use crate::contracts::encode_stats::{self, EncodeStats};
use crate::contracts::{
    BufferUse, BufferView, ResourceLifetime, ResourceUse, Semantic, TextureRange,
};
use crate::operations_draw_test_support::{Rig, geometry, quad, reads};
use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};

pub(super) fn noop_rig() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::with_device(device, queue)
}

/// Admits `operations` against `registry` and returns the result and what the admission did.
pub(super) fn admit_in(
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

#[test]
fn cloning_draw_work_shares_its_four_lists_and_edits_are_copy_on_write() {
    let mut rig = noop_rig();
    let original = rig.chain(1, 2).remove(0);
    let mut cloned = original.clone();
    let TypedWork::Draws { pass: original_pass, draws: original_draws } = &original.work else {
        unreachable!();
    };
    let TypedWork::Draws { pass: cloned_pass, draws: cloned_draws } = &cloned.work else {
        unreachable!();
    };
    assert_eq!(original.textures.as_ptr(), cloned.textures.as_ptr());
    assert_eq!(original.buffers.as_ptr(), cloned.buffers.as_ptr());
    assert_eq!(original_pass.uses.as_ptr(), cloned_pass.uses.as_ptr());
    assert_eq!(original_draws.as_ptr(), cloned_draws.as_ptr());

    cloned.textures.clear();
    cloned.buffers.clear();
    let TypedWork::Draws { pass, draws } = &mut cloned.work else {
        unreachable!();
    };
    pass.uses.clear();
    draws.clear();
    assert!(!original.textures.is_empty());
    assert!(!original.buffers.is_empty());
    let TypedWork::Draws { pass, draws } = &original.work else {
        unreachable!();
    };
    assert!(!pass.uses.is_empty());
    assert!(!draws.is_empty());
}

fn fresh_recording(operation: &TypedOperation) -> TypedOperation {
    let mut fresh = TypedOperation::new(operation.id, operation.work.clone());
    fresh.textures.clone_from(&operation.textures);
    fresh.buffers.clone_from(&operation.buffers);
    fresh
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

/// A packet built with a uniform group and vertex geometry, so a reuse walk can be told apart
/// from the declared uses and the version cells alone.
fn bound_packet(rig: &mut Rig) -> (TypedOperation, BufferView, BufferView) {
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    let group = rig.fill([1.0, 0.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let draw = rig
        .draw("fs", vec![group.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    let mut operation = TypedOperation::new(
        rig.pass("bound packet").id,
        TypedWork::Draws {
            pass: rig.pass("bound packet"),
            draws: vec![draw],
        },
    );
    operation.buffers = reads(&[&group.view], &[&vertex]);
    (operation, vertex, group.view)
}

#[test]
fn a_reused_operation_checks_its_draws_only_when_their_packet_data_changes() {
    let mut rig = noop_rig();
    let (operation, _vertex, _group) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));

    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(
        stats.draws_fresh_checked, 1,
        "the first reused packet checks its one draw"
    );
    assert_eq!(stats.draws_packet_reused, 0);

    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(stats.draws_packet_reused, 1, "the draw packet is reused");
    assert_eq!(
        stats.draws_fresh_checked, 0,
        "an unchanged draw is not checked again"
    );
}

#[test]
fn a_reused_operation_rechecks_a_draw_whose_pass_state_changed() {
    let mut rig = noop_rig();
    let (mut operation, _vertex, _group) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();

    let TypedWork::Draws { draws, .. } = &mut operation.work else {
        unreachable!()
    };
    draws[0] = draws[0].clone().with_scissor([0, 0, 2, 2]);
    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1, "pass state is packet-local");
    assert_eq!(stats.operations_reused, 0);
}

#[test]
fn a_reused_operation_rechecks_a_draw_whose_geometry_backing_changed() {
    let mut rig = noop_rig();
    let (operation, _vertex, _group) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();

    let replacement = rig.vertices(&[quad([-1.0, 1.0]), quad([-1.0, 1.0])].concat());
    let mut changed = operation.clone();
    *draws_of(&mut changed) = vec![
        rig.draw("fs_plain", Vec::new(), geometry(replacement.clone()))
            .unwrap(),
    ];
    changed.buffers = reads(&[], &[&replacement]);
    let (result, stats) = admit(&rig, vec![changed]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1, "geometry is packet-local");
    assert_eq!(stats.operations_reused, 0);
}

fn attachment(device: &wgpu::Device, size: u32, samples: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

fn import_as(
    registry: &mut ResourceRegistry,
    texture: &wgpu::Texture,
    semantic: Semantic,
) -> crate::contracts::AllocationKey {
    registry
        .import(
            texture,
            ResourceLifetime::FrameLocal,
            semantic,
            Some(0),
            &[],
        )
        .unwrap()
}

fn whole(
    registry: &ResourceRegistry,
    key: crate::contracts::AllocationKey,
    version: u32,
) -> crate::contracts::CheckedView {
    let range = TextureRange::single(0, 0, wgpu::TextureAspect::All);
    registry.view(key, range, version).unwrap()
}

fn draws_nothing(pass: crate::contracts::RasterPass) -> TypedOperation {
    let draws = Vec::new();
    TypedOperation::new(pass.id, TypedWork::Draws { pass, draws })
}

#[test]
fn a_reused_draw_rechecks_resolve_semantics_after_import_metadata_changes() {
    let mut rig = noop_rig();
    let source = attachment(&rig.device, 16, 4);
    let target = attachment(&rig.device, 16, 1);
    let stale = attachment(&rig.device, 4, 1);
    let source_key = import_as(&mut rig.registry, &source, Semantic::LinearColor);
    let target_key = import_as(&mut rig.registry, &target, Semantic::LinearColor);
    let stale_key = import_as(&mut rig.registry, &stale, Semantic::Unspecified);
    let mut pass = rig.pass("resolve semantic memo");
    pass.uses.push(ResourceUse::read(
        whole(&rig.registry, stale_key, 0),
        crate::contracts::UseKind::Sampled,
    ));
    let color = pass.colors[0].as_mut().unwrap();
    color.view = whole(&rig.registry, source_key, 1);
    color.resolve = Some(whole(&rig.registry, target_key, 1));
    let operation = draws_nothing(pass);
    settle(&rig, std::slice::from_ref(&operation));

    let keys = rig.registry.finish_imports();
    let mut next = ResourceRegistry::reusing_import_keys(keys);
    let source_again = import_as(&mut next, &source, Semantic::LinearColor);
    let target_again = import_as(&mut next, &target, Semantic::ExposedLinearColor);
    let stale_again = import_as(&mut next, &stale, Semantic::Unspecified);
    assert_eq!(
        [source_key, target_key, stale_key],
        [source_again, target_again, stale_again]
    );
    // The writer also makes the operation's sampled version stale, which a full admission
    // reports only after the resolve.
    let mut writer_pass = rig.pass("stale resolve memo use writer");
    writer_pass.colors[0].as_mut().unwrap().view = whole(&next, stale_key, 1);
    let writer = draws_nothing(writer_pass);
    let (reused, stats) = admit_in(&next, &rig.device, vec![writer.clone(), operation.clone()]);
    let unremembered = fresh_recording(&operation);
    let (fresh, _) = admit_in(&next, &rig.device, vec![writer, unremembered]);
    assert_eq!(reused, fresh);
    assert!(
        matches!(reused, Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::Raster(_)))
    );
    assert_eq!(stats.operations_reused, 1);
}

#[test]
fn a_reused_operation_rechecks_a_draw_when_only_its_binding_changes() {
    let mut rig = noop_rig();
    let (operation, vertex, _group) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();

    let other = rig.fill([0.0, 1.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let mut changed = operation.clone();
    let TypedWork::Draws { draws, .. } = &mut changed.work else {
        unreachable!()
    };
    draws[0] = rig
        .draw("fs", vec![other.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    let (result, stats) = admit(&rig, vec![changed]);
    assert!(matches!(
        result,
        Err(ContractError::Pass { source, .. })
            if matches!(*source, ContractError::Binding(_))
    ));
    assert_eq!(stats.operations_reused, 0);
    assert_eq!(stats.draws_packet_reused, 0);
}

#[test]
fn a_reused_operation_rechecks_a_draw_whose_uniform_backing_changed() {
    let mut rig = noop_rig();
    let (operation, vertex, group_view) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();

    let other = rig.fill([0.0, 1.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let mut changed = operation.clone();
    let TypedWork::Draws { draws, .. } = &mut changed.work else {
        unreachable!()
    };
    draws[0] = rig
        .draw("fs", vec![other.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    changed.buffers = reads(&[&other.view], &[&vertex]);
    let (result, stats) = admit(&rig, vec![changed]);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1, "bindings are packet-local");
    assert_eq!(stats.operations_reused, 0);
    let _ = group_view;
}

#[test]
fn a_reused_draw_still_refuses_when_the_registry_replaces_its_geometry_backing() {
    let mut rig = noop_rig();
    let (operation, vertex, _group) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(
        stats.draws_packet_reused, 1,
        "precondition: packet was reused"
    );

    let key = vertex.allocation();
    let replacement = rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("replacement vertices"),
        size: 48,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    // The fixture imports vertices read-only; upgrade so the registry accepts a replacement.
    rig.registry
        .upgrade_buffer_lifetime(key, ResourceLifetime::PersistentMutable)
        .unwrap();
    rig.registry.replace_buffer(key, &replacement).unwrap();

    let (result, stats) = admit(&rig, vec![operation]);
    assert!(result.is_err(), "stale geometry backing must refuse");
    assert_eq!(
        stats.draws_packet_reused, 0,
        "freshness is checked on every reuse"
    );
}

#[test]
fn a_reused_draw_still_refuses_when_a_uniform_backing_is_replaced_under_its_key() {
    let mut rig = noop_rig();
    let (operation, _vertex, group_view) = bound_packet(&mut rig);
    settle(&rig, std::slice::from_ref(&operation));
    let (result, _) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(
        stats.draws_packet_reused, 1,
        "precondition: packet was reused"
    );

    let key = group_view.allocation();
    let replacement = rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("replacement uniform"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    rig.registry
        .upgrade_buffer_lifetime(key, ResourceLifetime::PersistentMutable)
        .unwrap();
    rig.registry.replace_buffer(key, &replacement).unwrap();

    let (result, stats) = admit(&rig, vec![operation]);
    assert!(result.is_err(), "stale uniform backing must refuse");
    assert_eq!(
        stats.draws_packet_reused, 0,
        "freshness is checked on every reuse"
    );
}

/// Imports a texture that can be sampled, at version 1.
fn import_sampled_texture(rig: &mut Rig) -> crate::contracts::AllocationKey {
    let sampled_texture = rig.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("memo sampled texture"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    rig.registry
        .import(
            &sampled_texture,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            Some(1),
            &[],
        )
        .unwrap()
}

#[test]
fn a_reused_operation_rechecks_when_a_bound_texture_version_changes() {
    let mut rig = noop_rig();
    // A texture only ever sampled by the operation, never attached in its pass, so a version
    // refusal cannot hide behind a hazard between a sampled read and an attachment.
    let sampled_key = import_sampled_texture(&mut rig);
    let sampled = rig
        .registry
        .view(
            sampled_key,
            TextureRange::single(0, 0, wgpu::TextureAspect::All),
            1,
        )
        .unwrap();

    let (mut operation, vertex, _group) = bound_packet(&mut rig);
    pass_of(&mut operation).uses.push(ResourceUse::read(
        sampled,
        crate::contracts::UseKind::Sampled,
    ));
    settle(&rig, std::slice::from_ref(&operation));
    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(
        stats.operations_reused, 1,
        "precondition: operation is memoized"
    );

    // The same operation, unchanged, after a writer advances the sampled texture to version 2.
    let mut writer_pass = rig.pass("memo writer");
    writer_pass.colors[0].as_mut().unwrap().view = rig
        .registry
        .view(
            sampled_key,
            TextureRange::single(0, 0, wgpu::TextureAspect::All),
            2,
        )
        .unwrap();
    let writer = TypedOperation::new(
        writer_pass.id,
        TypedWork::Draws {
            pass: writer_pass,
            draws: vec![
                rig.draw("fs_plain", Vec::new(), geometry(vertex.clone()))
                    .unwrap(),
            ],
        },
    );
    let mut writer = writer;
    writer.buffers = reads(&[], &[&vertex]);

    let (result, stats) = admit(&rig, vec![writer, operation]);
    assert!(
        refused_for_producer(result),
        "the memoized sampled read of version 1 is refused once version 2 is available"
    );
    assert_eq!(
        stats.operations_reused, 1,
        "the refusal came from the memoized path's version walk"
    );
}
