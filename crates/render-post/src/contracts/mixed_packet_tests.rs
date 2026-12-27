//! Repeated packet identities in a single admitted draw list.
use super::*;

/// Two packets share geometry but use different uniform buffers. Nonadjacent repeats
/// distinguish packet reuse from simply skipping consecutive copies of a draw.
fn mixed_packet(rig: &mut Rig) -> (TypedOperation, BufferView, BufferView, BufferView) {
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    let first = rig.fill([1.0, 0.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let second = rig.fill([0.0, 1.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let draw_a = rig
        .draw("fs", vec![first.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    let draw_b = rig
        .draw(
            "fs",
            vec![second.bindings.clone()],
            geometry(vertex.clone()),
        )
        .unwrap();
    let mut operation = TypedOperation::new(
        rig.pass("mixed packet").id,
        TypedWork::Draws {
            pass: rig.pass("mixed packet"),
            draws: vec![draw_a.clone(), draw_b.clone(), draw_a, draw_b].into(),
        },
    );
    operation.buffers = reads(&[&first.view, &second.view], &[&vertex]).into();
    (operation, vertex, first.view, second.view)
}

fn replace_buffer_backing(
    rig: &mut Rig,
    key: crate::contracts::AllocationKey,
    buffer: &wgpu::Buffer,
) {
    rig.registry
        .upgrade_buffer_lifetime(key, ResourceLifetime::PersistentMutable)
        .unwrap();
    rig.registry.replace_buffer(key, buffer).unwrap();
}

fn fresh_buffer(rig: &Rig, size: u64, usage: wgpu::BufferUsages, label: &str) -> wgpu::Buffer {
    rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

fn check_packets(rig: &Rig, operation: &TypedOperation, expected: (usize, usize)) {
    let (result, stats) = admit(rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(
        (stats.draws_fresh_checked, stats.draws_packet_reused),
        expected
    );
}

fn warm_mixed(rig: &Rig, operation: &TypedOperation) {
    settle(rig, std::slice::from_ref(operation));
    check_packets(rig, operation, (2, 0));
    check_packets(rig, operation, (0, 2));
}

#[test]
fn a_mixed_recording_warms_both_packets_and_then_reuses_both_with_zero_freshness_walks() {
    let mut rig = noop_rig();
    let (operation, ..) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);
    let (result, stats) = admit(&rig, vec![operation]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(stats.draws_packet_reused, 2);
    assert_eq!(stats.draws_fresh_checked, 0);
}

#[test]
fn changing_an_unrelated_backing_requires_one_new_check_per_distinct_packet() {
    let mut rig = noop_rig();
    let spare = rig.vertices(&quad([-1.0, 1.0]));
    let (operation, ..) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    // The declared uses remain valid, so this exercises revision invalidation
    // independently of rejection in the version walk.
    let replacement = fresh_buffer(&rig, 48, wgpu::BufferUsages::VERTEX, "spare");
    replace_buffer_backing(&mut rig, spare.allocation(), &replacement);
    check_packets(&rig, &operation, (2, 0));
    check_packets(&rig, &operation, (0, 2));
}

#[test]
fn a_mixed_recording_still_refuses_when_an_old_version_is_replayed() {
    let mut rig = noop_rig();
    let (mut operation, _vertex, _first, _second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    // Changing the clear into a load forces full validation. There is no producer
    // of the requested version in this list.
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        unreachable!()
    };
    let color = std::sync::Arc::make_mut(&mut pass.colors)[0]
        .as_mut()
        .unwrap();
    color.before = Some(1);
    color.load = AttachmentLoad::Load;
    let (result, stats) = admit(&rig, vec![operation]);
    assert!(refused_for_producer(result), "old version must refuse");
    assert_eq!(
        stats.operations_reused, 0,
        "refusal happens in the version walk, not as a reuse"
    );
}

#[test]
fn a_mixed_recording_refuses_when_a_non_first_packet_backing_is_replaced() {
    let mut rig = noop_rig();
    let (operation, _vertex, _first, second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    let replacement = fresh_buffer(
        &rig,
        16,
        wgpu::BufferUsages::UNIFORM,
        "replacement second uniform",
    );
    replace_buffer_backing(&mut rig, second.allocation(), &replacement);

    let (result, stats) = admit(&rig, vec![operation]);
    assert!(result.is_err(), "stale second packet backing must refuse");
    assert_eq!(
        stats.draws_packet_reused, 0,
        "the revision bump defeats reuse; no packet is reused after replacement"
    );
    // Stale declarations are rejected before packet checks.
    assert_eq!(stats.draws_fresh_checked, 0);
}

#[test]
fn a_mixed_recording_refuses_when_the_first_packet_backing_is_replaced() {
    let mut rig = noop_rig();
    let (operation, _vertex, first, _second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    let replacement = fresh_buffer(
        &rig,
        16,
        wgpu::BufferUsages::UNIFORM,
        "replacement first uniform",
    );
    replace_buffer_backing(&mut rig, first.allocation(), &replacement);

    let (result, stats) = admit(&rig, vec![operation]);
    assert!(result.is_err(), "stale first packet backing must refuse");
    assert_eq!(stats.draws_packet_reused, 0);
    assert_eq!(stats.draws_fresh_checked, 0);
}

#[test]
fn a_mixed_recording_refuses_when_a_shared_geometry_backing_is_replaced() {
    let mut rig = noop_rig();
    let (operation, vertex, _first, _second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    let replacement = fresh_buffer(
        &rig,
        48,
        wgpu::BufferUsages::VERTEX,
        "replacement mixed vertices",
    );
    replace_buffer_backing(&mut rig, vertex.allocation(), &replacement);

    let (result, stats) = admit(&rig, vec![operation]);
    assert!(result.is_err(), "stale shared geometry backing must refuse");
    assert_eq!(stats.draws_packet_reused, 0);
    assert_eq!(stats.draws_fresh_checked, 0);
}

#[test]
fn a_mixed_recording_reorders_to_full_validation_when_draws_are_reordered() {
    let mut rig = noop_rig();
    let (mut operation, _vertex, _first, _second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    // Swap the first two draws (B, A, A, B). The operation memo compares
    // draws with `same_packet`, so the reordered operation differs from the
    // remembered one and is checked in full.
    let TypedWork::Draws { draws, .. } = &mut operation.work else {
        unreachable!()
    };
    std::sync::Arc::make_mut(draws).swap(0, 1);
    let (result, stats) = admit(&rig, vec![operation.clone()]);
    result.unwrap();
    assert_eq!(
        stats.operations_validated, 1,
        "reordered draws are not the remembered operation"
    );
    assert_eq!(stats.operations_reused, 0);
    assert_eq!(
        stats.draw_ops_changed, 1,
        "the change is reported as a changed draw operation"
    );

    // A new snapshot cannot inherit the previous order's successful packet check.
    for expected in [(2, 0), (0, 2)] {
        let (result, stats) = admit(&rig, vec![operation.clone()]);
        result.unwrap();
        assert_eq!(stats.operations_reused, 1);
        assert_eq!(
            (stats.draws_fresh_checked, stats.draws_packet_reused),
            expected,
            "reordered snapshot"
        );
    }
}

#[test]
fn a_mixed_recording_reorders_to_full_validation_when_a_draw_is_rebound() {
    let mut rig = noop_rig();
    let (mut operation, vertex, _first, second) = mixed_packet(&mut rig);
    warm_mixed(&rig, &operation);

    // Both occurrences of A must now read the replacement declared below.
    let other = rig.fill([0.0, 0.0, 1.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let TypedWork::Draws { draws, .. } = &mut operation.work else {
        unreachable!()
    };
    let rebound_a = draws[0]
        .rebind(vec![other.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    let rebound_a_again = draws[2]
        .rebind(vec![other.bindings.clone()], geometry(vertex.clone()))
        .unwrap();
    let list = std::sync::Arc::make_mut(draws);
    list[0] = rebound_a;
    list[2] = rebound_a_again;
    operation.buffers = reads(&[&other.view, &second], &[&vertex]).into();
    let (result, stats) = admit(&rig, vec![operation]);
    result.unwrap();
    assert_eq!(
        stats.operations_validated, 1,
        "a rebound draw is not the remembered packet"
    );
    assert_eq!(stats.operations_reused, 0);
    assert_eq!(stats.draw_ops_changed, 1);
}

#[test]
fn a_wide_replayed_list_checks_each_distinct_packet_once_then_reuses_all_of_them() {
    let mut rig = noop_rig();
    let (mut operation, vertex, _) = bound_packet(&mut rig);
    let draws = draws_of(&mut operation);
    let first = draws[0].clone();
    for _ in 1..32 {
        std::sync::Arc::make_mut(draws).push(
            first
                .rebind(first.bindings().to_vec(), geometry(vertex.clone()))
                .unwrap(),
        );
    }
    std::sync::Arc::make_mut(draws).extend_from_within(..);
    settle(&rig, std::slice::from_ref(&operation));
    for expected in [(32, 0), (0, 32), (0, 32)] {
        let (result, stats) = admit(&rig, vec![operation.clone()]);
        result.unwrap();
        assert_eq!(stats.operations_reused, 1);
        assert_eq!(
            (stats.draws_fresh_checked, stats.draws_packet_reused),
            expected,
            "wide packet reuse"
        );
    }
}
