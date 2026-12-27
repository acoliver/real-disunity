//! The stock schedule moves the version cells past an admitted packet once per run, and refuses
//! what the per-operation walk refuses.
use super::*;
use crate::contracts::CompiledOperations;
use crate::contracts::encode_stats;
use crate::contracts::operation_validation::{
    Accesses, set_reference_walk, take_run_checks, take_version_walks,
};
use crate::operations_draw_test_support::Rig;

fn unadmitted(device: &wgpu::Device, operations: Vec<TypedOperation>) -> CompiledOperations {
    let accesses = operations.iter().map(|_| Accesses::default()).collect();
    CompiledOperations {
        operations,
        labels: std::sync::OnceLock::new(),
        accesses: std::sync::Arc::new(accesses),
        reads: Vec::new(),
        device: device.clone(),
        census: worldrunner_render_gpu::census::MemoryCensus::new(),
        staging: std::sync::OnceLock::new(),
        run: std::sync::OnceLock::new(),
    }
}

/// The compiled pass count, or the refusal, for `packet` against a copy of the rig's registry.
fn outcome(rig: &Rig, packet: &CompiledOperations, reference: bool) -> Result<usize, String> {
    let entries = FrameEntries::ProgramThenFeatures {
        packet,
        registry: &rig.registry,
        passes: &[],
    };
    set_reference_walk(reference);
    let result = compile_entries(
        &rig.device,
        Checks::Contract,
        &entries.project(),
        &[],
        &[],
        &mut rig.registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    );
    set_reference_walk(false);
    result
        .map(|raster| raster.passes.len())
        .map_err(|error| format!("{error:?}"))
}

fn rig() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::with_device(device, queue)
}

fn assert_same_as_walk(rig: &Rig, packet: &CompiledOperations) -> Result<usize, String> {
    let summarised = outcome(rig, packet, false);
    let walked = outcome(rig, packet, true);
    assert_eq!(summarised, walked);
    summarised
}

#[test]
fn a_run_of_chained_operations_is_checked_against_the_timeline_once() {
    const OPERATIONS: u32 = 6;
    let mut rig = rig();
    let operations = rig.chain(OPERATIONS, 1);
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    encode_stats::take();
    take_version_walks();
    take_run_checks();
    assert_eq!(outcome(&rig, &packet, false), Ok(OPERATIONS as usize));
    assert_eq!(
        (take_version_walks(), take_run_checks()),
        (0, 1),
        "one summarised check for the run, no per-operation walk"
    );
    assert_eq!(outcome(&rig, &packet, true), Ok(OPERATIONS as usize));
    assert_eq!(
        (take_version_walks(), take_run_checks()),
        (OPERATIONS as usize, 0),
        "the reference walks each operation"
    );
}

#[test]
fn an_admitted_chain_compiles_the_same_summarised_and_walked() {
    let mut rig = rig();
    let operations = rig.chain(5, 2);
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    assert_eq!(assert_same_as_walk(&rig, &packet), Ok(5));
}

#[test]
fn a_read_of_a_version_the_run_did_not_write_is_refused_as_the_walk_refuses_it() {
    let mut rig = rig();
    let mut operations = rig.chain(5, 1);
    let TypedWork::Draws { pass, .. } = &mut operations[2].work else {
        panic!("chained operations draw");
    };
    std::sync::Arc::make_mut(&mut pass.colors)[0]
        .as_mut()
        .unwrap()
        .before = Some(7);
    let packet = unadmitted(&rig.device, operations);
    let refused = assert_same_as_walk(&rig, &packet).unwrap_err();
    assert!(refused.contains("Producer"), "{refused}");
}

#[test]
fn a_run_whose_first_read_is_stale_against_the_timeline_is_refused_as_the_walk_refuses_it() {
    let mut rig = rig();
    let mut operations = rig.chain(4, 1);
    // The first operation of the run loads a version nothing has written.
    operations.remove(0);
    let packet = unadmitted(&rig.device, operations);
    let refused = assert_same_as_walk(&rig, &packet).unwrap_err();
    assert!(refused.contains("Producer"), "{refused}");
}

#[test]
fn a_write_that_does_not_advance_a_version_is_refused_as_the_walk_refuses_it() {
    let mut rig = rig();
    let mut operations = rig.chain(4, 1);
    let first = operations[0].clone();
    // The same version written twice in one run.
    operations.insert(1, first);
    operations[1].id = RasterId::new(StageId::new("chained", 0), 9);
    let packet = unadmitted(&rig.device, operations);
    assert!(assert_same_as_walk(&rig, &packet).is_err());
}
