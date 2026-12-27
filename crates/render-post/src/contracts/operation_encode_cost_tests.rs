//! What encoding a compiled draw operation costs when the same list is encoded again. A noop
//! device is enough: the counts show which commands the encode recorded, not what they drew.
use super::*;
use crate::contracts::encode_stats::{self, EncodeStats};
use crate::contracts::{BufferView, CheckedDraw};
use crate::operations_draw_test_support::{Rig, geometry, quad, reads};

fn noop_rig() -> (Rig, BufferView) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut rig = Rig::with_device(device, queue);
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    (rig, vertex)
}

fn plain(rig: &Rig, vertex: &BufferView) -> CheckedDraw {
    rig.draw("fs_plain", Vec::new(), geometry(vertex.clone()))
        .unwrap()
}

fn list(rig: &Rig, vertex: &BufferView, draws: Vec<CheckedDraw>) -> TypedOperation {
    let pass = rig.pass("encode cost");
    let mut operation = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: draws.into(),
        },
    );
    operation.buffers = reads(&[], &[vertex]).into();
    operation
}

/// Admits and encodes `operation` once and returns what the encode alone did.
fn encode(rig: &Rig, operation: &TypedOperation) -> EncodeStats {
    let compiled = rig
        .registry
        .compile_operations(&rig.device, vec![operation.clone()])
        .unwrap();
    let mut encoder = rig
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encode_stats::take();
    compiled
        .encode(&rig.registry, &mut encoder, None, |_, _| {})
        .unwrap();
    let stats = encode_stats::take();
    rig.queue.submit([encoder.finish()]);
    stats
}

#[test]
fn encoding_an_unchanged_list_again_replays_a_bundle_and_records_no_draws() {
    let (rig, vertex) = noop_rig();
    let draws = (0..4).map(|_| plain(&rig, &vertex)).collect();
    let operation = list(&rig, &vertex, draws);

    let first = encode(&rig, &operation);
    assert_eq!(
        first,
        EncodeStats {
            draws_recorded: 4,
            passes_begun: 1,
            ..EncodeStats::default()
        },
        "the first encode of a list records its draws one by one"
    );

    let second = encode(&rig, &operation);
    assert_eq!(
        second,
        EncodeStats {
            bundles_built: 1,
            bundles_executed: 1,
            passes_begun: 1,
            ..EncodeStats::default()
        },
        "the second encode of the same list builds its bundle and records no draw"
    );

    let third = encode(&rig, &operation);
    assert_eq!(
        third,
        EncodeStats {
            bundles_executed: 1,
            passes_begun: 1,
            ..EncodeStats::default()
        },
        "later encodes reuse the bundle"
    );
}

#[test]
fn a_list_authored_again_each_update_never_builds_a_bundle() {
    let (rig, vertex) = noop_rig();
    let mut total = EncodeStats::default();
    for _ in 0..3 {
        let draws = (0..4).map(|_| plain(&rig, &vertex)).collect();
        let stats = encode(&rig, &list(&rig, &vertex, draws));
        total.bundles_built += stats.bundles_built;
        total.bundles_executed += stats.bundles_executed;
        total.draws_recorded += stats.draws_recorded;
    }
    assert_eq!(
        total,
        EncodeStats {
            draws_recorded: 12,
            ..EncodeStats::default()
        }
    );
}

#[test]
fn runs_split_where_stencil_reference_viewport_or_scissor_change() {
    let (rig, vertex) = noop_rig();
    let base = plain(&rig, &vertex);
    let scissor = base.clone().with_scissor([0, 0, 2, 4]);
    let viewport = base.clone().with_viewport([0.0, 0.0, 2.0, 4.0]);
    let stencil = base.clone().with_stencil_reference(1);
    // Runs: the first two draws, the scissor and the draw that inherits it, the viewport, and the
    // stencil reference with the draw that repeats it.
    let draws = vec![
        base.clone(),
        base.clone(),
        scissor.clone(),
        scissor,
        viewport,
        stencil.clone(),
        stencil,
    ];
    let operation = list(&rig, &vertex, draws);
    assert_eq!(encode(&rig, &operation).bundles_built, 0);

    let second = encode(&rig, &operation);
    assert_eq!(second.bundles_built, 4, "changes plus one");
    assert_eq!(second.bundles_executed, 4);
    assert_eq!(second.draws_recorded, 0);
}

#[test]
fn a_recorded_bundle_is_not_replayed_for_draws_that_changed() {
    let (rig, vertex) = noop_rig();
    let operation = list(
        &rig,
        &vertex,
        vec![plain(&rig, &vertex), plain(&rig, &vertex)],
    );
    encode(&rig, &operation);
    assert_eq!(encode(&rig, &operation).bundles_built, 1);

    // A clone shares the recording, so editing its draws must not replay the old bundle.
    let mut edited = operation.clone();
    let TypedWork::Draws { draws, .. } = &mut edited.work else {
        unreachable!();
    };
    std::sync::Arc::make_mut(draws).push(plain(&rig, &vertex));
    let stats = encode(&rig, &edited);
    assert_eq!(stats.bundles_executed, 0);
    assert_eq!(stats.draws_recorded, 3);

    let mut restyled = operation.clone();
    let TypedWork::Draws { draws, .. } = &mut restyled.work else {
        unreachable!();
    };
    std::sync::Arc::make_mut(draws)[1] = draws[1].clone().with_scissor([0, 0, 1, 1]);
    let stats = encode(&rig, &restyled);
    assert_eq!(stats.bundles_executed, 0);
    assert_eq!(stats.draws_recorded, 2);
}

/// `operation` with one more plain draw. It shares the recording, as an operation does when its
/// draws change.
fn with_extra_draw(rig: &Rig, vertex: &BufferView, operation: &TypedOperation) -> TypedOperation {
    let mut changed = operation.clone();
    let TypedWork::Draws { draws, .. } = &mut changed.work else {
        unreachable!();
    };
    std::sync::Arc::make_mut(draws).push(plain(rig, vertex));
    changed
}

/// An encode that records `draws_recorded` draws one by one.
fn recorded_one_by_one(draws_recorded: usize) -> EncodeStats {
    EncodeStats {
        draws_recorded,
        passes_begun: 1,
        ..EncodeStats::default()
    }
}

/// An encode that executes one bundle, built now when `bundles_built` is 1, and records no draw.
fn replayed(bundles_built: usize) -> EncodeStats {
    EncodeStats {
        bundles_built,
        bundles_executed: 1,
        passes_begun: 1,
        ..EncodeStats::default()
    }
}

fn two_draws(rig: &Rig, vertex: &BufferView) -> TypedOperation {
    list(rig, vertex, vec![plain(rig, vertex), plain(rig, vertex)])
}

#[test]
fn a_list_whose_draws_changed_is_bundled_again_once_they_hold_steady_for_two_encodes() {
    let (rig, vertex) = noop_rig();
    let a = two_draws(&rig, &vertex);
    let b = with_extra_draw(&rig, &vertex, &a);
    assert_eq!(encode(&rig, &a), recorded_one_by_one(2));
    assert_eq!(encode(&rig, &a), replayed(1));

    assert_eq!(
        encode(&rig, &b),
        recorded_one_by_one(3),
        "the first encode of changed draws records them one by one"
    );
    assert_eq!(
        encode(&rig, &b),
        replayed(1),
        "the second identical encode builds the new bundle and records no draw"
    );
    assert_eq!(
        encode(&rig, &b),
        replayed(0),
        "later encodes reuse the new bundle"
    );
}

#[test]
fn a_list_that_flickers_between_two_sets_of_draws_builds_no_further_bundle() {
    let (rig, vertex) = noop_rig();
    let a = two_draws(&rig, &vertex);
    let b = with_extra_draw(&rig, &vertex, &a);
    encode(&rig, &a);
    assert_eq!(encode(&rig, &a), replayed(1));

    let mut total = EncodeStats::default();
    for operation in [&b, &a, &b, &a, &b, &a] {
        let stats = encode(&rig, operation);
        total.bundles_built += stats.bundles_built;
        total.bundles_executed += stats.bundles_executed;
        total.draws_recorded += stats.draws_recorded;
    }
    assert_eq!(
        total,
        EncodeStats {
            bundles_executed: 3,
            draws_recorded: 9,
            ..EncodeStats::default()
        },
        "each b is recorded one by one; each a replays the bundle that is still held"
    );
}

#[test]
fn a_list_that_changes_back_is_bundled_again_for_its_second_identical_encode() {
    let (rig, vertex) = noop_rig();
    let a = two_draws(&rig, &vertex);
    let b = with_extra_draw(&rig, &vertex, &a);
    encode(&rig, &a);
    encode(&rig, &a);
    encode(&rig, &b);
    assert_eq!(encode(&rig, &b), replayed(1));

    assert_eq!(
        encode(&rig, &a),
        recorded_one_by_one(2),
        "the older recording was replaced, so a is a change again"
    );
    assert_eq!(encode(&rig, &a), replayed(1));
    assert_eq!(encode(&rig, &a), replayed(0));
}

#[test]
fn taking_the_encode_stats_returns_what_admissions_and_an_encode_counted_and_then_zero() {
    let (rig, vertex) = noop_rig();
    let draws = (0..2).map(|_| plain(&rig, &vertex)).collect();
    let operation = list(&rig, &vertex, draws);
    crate::contracts::take_encode_stats();

    // A recording takes two admissions to remember an operation; the third skips its own checks.
    let mut compiled = None;
    for _ in 0..3 {
        compiled = Some(
            rig.registry
                .compile_operations(&rig.device, vec![operation.clone()])
                .unwrap(),
        );
    }
    let mut encoder = rig
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    compiled
        .unwrap()
        .encode(&rig.registry, &mut encoder, None, |_, _| {})
        .unwrap();
    rig.queue.submit([encoder.finish()]);

    let totals = crate::contracts::take_encode_stats();
    assert_eq!(
        totals,
        EncodeStats {
            operations_validated: 2,
            operations_reused: 1,
            draws_validated: 4,
            // The reused admission checks the two distinct packet data once, and reuses
            // neither packet from an earlier admission.
            draws_fresh_checked: 2,
            draws_recorded: 2,
            passes_begun: 1,
            // Each full check says why: the first admission is fresh, the second unremembered.
            draw_ops_fresh: 1,
            draw_ops_unremembered: 1,
            ..EncodeStats::default()
        }
    );
    assert_eq!(
        crate::contracts::take_encode_stats(),
        EncodeStats::default()
    );
}
