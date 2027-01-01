//! A compute pass in a capture: the capture refuses a write it does not declare before any feature
//! commits, whether or not a program operation is scheduled ahead of the pass.
use super::*;
use worldrunner_render_gpu::submission::capture::{
    CaptureError, CaptureWrites, PreparedSuffix, WriteError, WriteKey,
};

use crate::contracts::{
    CompiledOperations, ContractError, RasterId, ResourceRegistry, TypedOperation, TypedWork,
};
use crate::{AuthoredEntry, FrameEntries, ProgramImports, StageId};

struct Captured {
    outcome: Result<(), CaptureError<FrameError>>,
    /// The key of the chain's allocation, which the compute pass writes.
    chain_key: WriteKey,
    log: Vec<String>,
    commits: usize,
}

/// Declares capture writes to the seed and output, and to the chain only when `own_chain`.
/// Returns the contract, the key of the chain's allocation and the publication key.
fn capture_contract(
    chain: &mut PostChain<CopyOutput>,
    rig: &Rig,
    own_chain: bool,
) -> (CaptureWrites, WriteKey, WriteKey) {
    let mut key = |texture: &wgpu::Texture| chain.capture_write_keys(&[texture]).unwrap()[0];
    let (seed_key, out_key, chain_key) = (key(&rig.seed), key(&rig.out), key(&rig.chain));
    let mut owned = vec![seed_key, out_key];
    if own_chain {
        owned.push(chain_key);
    }
    let publication = WriteKey::Resident(1);
    let suffix: Vec<_> = owned.iter().copied().chain([publication]).collect();
    let contract = CaptureWrites::new([], suffix, owned).unwrap();
    (contract, chain_key, publication)
}

/// One program operation that binds and writes nothing.
fn idle_program(device: &wgpu::Device, registry: &ResourceRegistry) -> CompiledOperations {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl("@compute @workgroup_size(1) fn main() {}".into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let operation = TypedOperation::new(
        RasterId::new(StageId::new("idle program", 0), 0),
        TypedWork::Compute {
            pipeline,
            bindings: vec![],
            workgroups: [1; 3],
        },
    );
    registry
        .compile_operations(device, vec![operation])
        .unwrap()
}

/// Encodes `frame()` with `dispatches()` staged as the suffix of a capture whose contract
/// declares the writes to the seed and the output, and to the chain only when `own_chain`.
fn captured(own_chain: bool) -> Captured {
    let (passes, _) = frame();
    capture(&Rig::new(), own_chain, FrameEntries::Declared(&passes))
}

/// As [`captured`], with a program operation scheduled ahead of the frame's passes.
fn captured_after_a_program(own_chain: bool) -> Captured {
    let rig = Rig::new();
    let registry = ResourceRegistry::default();
    let program = idle_program(&rig.device, &registry);
    let (passes, _) = frame();
    let entries: Vec<_> = [AuthoredEntry::Program {
        entry: PassEntry::new(PassSlot::GameProgram),
        operation: &program.operations()[0],
    }]
    .into_iter()
    .chain(passes.iter().map(AuthoredEntry::Feature))
    .collect();
    let imports = ProgramImports::from_packet(&registry, &program);
    capture(
        &rig,
        own_chain,
        FrameEntries::Mixed {
            entries: &entries,
            imports,
        },
    )
}

fn capture(rig: &Rig, own_chain: bool, entries: FrameEntries<'_>) -> Captured {
    let mut chain = post_chain(rig);
    let (contract, chain_key, publication) = capture_contract(&mut chain, rig, own_chain);
    let (_, declarations) = frame();
    let views = rig.views();
    let (log, commits) = (Log::default(), Arc::new(AtomicUsize::new(0)));
    let mut prepared = prepared_features(rig, &log, &commits, dispatches());
    let mut borrowed = borrow(declarations, &mut prepared);
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let continuation = authority
        .begin_capture(
            &rig.device,
            contract,
            (),
            |_, _, ()| Ok::<_, FrameError>(()),
        )
        .unwrap()
        .submit()
        .unwrap();
    let result = continuation.resume(
        &rig.device,
        |_, _| Ok::<_, FrameError>(()),
        |encoder, edits, (), ()| {
            edits.stage_write(publication, || {}).unwrap();
            chain.encode_geometry(
                &rig.device,
                encoder,
                &FramePlan {
                    entries,
                    views: &views,
                    requested: &[],
                },
                &mut borrowed,
            )
        },
    );
    let outcome = finish_recorded_capture(result, &authority, &rig.device);
    drop(borrowed);
    let log = log.read().clone();
    Captured {
        outcome,
        chain_key,
        log,
        commits: commits.load(Ordering::SeqCst),
    }
}

fn finish_recorded_capture(
    result: Result<PreparedSuffix<()>, CaptureError<FrameError>>,
    authority: &SubmissionAuthority,
    device: &wgpu::Device,
) -> Result<(), CaptureError<FrameError>> {
    match result {
        Ok(suffix) => suffix
            .submit()
            .unwrap()
            .finish(device, |_, _| Ok::<_, ()>(()))
            .map_err(|_| unreachable!("the capture finishes")),
        Err(error) => {
            authority.drain_captures(device).unwrap();
            Err(error)
        }
    }
}

fn assert_recorded(owned: &Captured) {
    assert!(
        owned.outcome.is_ok(),
        "the capture declares every write: {:?}",
        owned.outcome
    );
    assert!(
        owned.log.contains(&"compute: mip 2".to_owned()),
        "the compute pass recorded: {:?}",
        owned.log
    );
}

fn assert_refused_before_commits(refused: &Captured) {
    // The frame's encoding refuses the undeclared write, so the capture's suffix never runs.
    let Err(CaptureError::Preparation(FrameError::ResourceContract(ContractError::CaptureWrite(
        WriteError::Undeclared(undeclared),
    )))) = &refused.outcome
    else {
        panic!(
            "the compute pass's write of the chain is not declared: {:?}",
            refused.outcome
        );
    };
    assert_eq!(*undeclared, refused.chain_key);
    assert!(
        !refused
            .log
            .iter()
            .any(|entry| entry.starts_with("compute:")),
        "nothing was recorded in the compute pass: {:?}",
        refused.log
    );
    assert_eq!(refused.commits, 0, "the refused capture ran no commit");
}

#[test]
fn a_compute_pass_writes_in_a_capture_only_the_allocations_the_capture_declares() {
    assert_recorded(&captured(true));
    assert_refused_before_commits(&captured(false));
}

#[test]
fn a_program_ahead_of_a_compute_pass_leaves_its_capture_refusal_before_commits() {
    assert_recorded(&captured_after_a_program(true));
    assert_refused_before_commits(&captured_after_a_program(false));
}
