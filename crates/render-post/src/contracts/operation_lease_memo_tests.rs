//! A reused draw packet may skip its freshness walk only when the declared uses
//! guarantee the lease of every leased view the packet binds. An unleased declared
//! sampled view covering a leased draw binding does not guarantee it.
use super::operation_admit_memo_tests::{admit_in, noop_rig};
use super::*;
use crate::contracts::{
    BufferView, CheckedBindings, CheckedDraw, CheckedView, ResourceImportKeys, ResourceLifetime,
    ResourceUse, Semantic, TextureBinding, TextureBindingKind, TextureRange,
};
use crate::operations_draw_test_support::{Rig, geometry, quad, reads};
use std::sync::{Arc, OnceLock, mpsc};
use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};

fn refused_lease(result: Result<(), ContractError>) -> bool {
    matches!(
        result,
        Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::Lease(_))
    )
}

fn refused_identity(result: Result<(), ContractError>) -> bool {
    matches!(
        result,
        Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::Identity(_))
    )
}

/// The same operation with a fresh recording, so admission checks it in full.
fn fresh_recording(operation: &TypedOperation) -> TypedOperation {
    let mut fresh = TypedOperation::new(operation.id, operation.work.clone());
    fresh.textures.clone_from(&operation.textures);
    fresh.buffers.clone_from(&operation.buffers);
    fresh
}

const SAMPLED_SHADER: &str = "@group(0) @binding(0) var tex: texture_2d<f32>;
@vertex fn vs(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(p, 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(tex, vec2(0, 0), 0); }";

fn sampled_draw(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    group: CheckedBindings,
    vertex: BufferView,
) -> CheckedDraw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x2];
    let descriptor = wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &ATTRIBUTES,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    };
    CheckedDraw::with_geometry(device, &descriptor, vec![group], geometry(vertex)).unwrap()
}

/// A registry reusing the imported keys, with the target and vertex imported as in the
/// original registry and the sampled texture imported leased under `owner`.
fn registry_for_owner<T: Send + 'static>(
    keys: ResourceImportKeys,
    rig: &Rig,
    vertex: &BufferView,
    sampled: &wgpu::Texture,
    owner: &FrameOwner<T>,
) -> ResourceRegistry {
    let mut registry = ResourceRegistry::reusing_import_keys(keys);
    registry
        .import(
            &rig.target,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            None,
            &[],
        )
        .unwrap();
    registry
        .import_buffer(vertex.buffer(), ResourceLifetime::ImportedReadOnly, Some(0))
        .unwrap();
    registry
        .import_leased(sampled, &owner.lease(), Semantic::Unspecified, Some(0))
        .unwrap();
    registry
}

struct Scenario<T: Send + 'static = ()> {
    r1: ResourceRegistry,
    keys: ResourceImportKeys,
    operation: TypedOperation,
    owner: FrameOwner<T>,
    vertex: BufferView,
    sampled: wgpu::Texture,
}

/// R0 (`rig.registry`) imports the target, vertex and sampled texture unleased. R1 reuses
/// those import keys but imports the sampled texture leased under owner A. The operation
/// declares the sampled read from `leased_declaration` (the R1 leased view when true, the
/// R0 unleased view when false) over a draw whose binding is the R1 leased view.
fn scenario(rig: &mut Rig, leased_declaration: bool) -> Scenario {
    scenario_owning(rig, leased_declaration, ())
}

fn scenario_owning<T: Send + 'static>(
    rig: &mut Rig,
    leased_declaration: bool,
    payload: T,
) -> Scenario<T> {
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    let sampled = sampled_texture(&rig.device);
    let sampled_key = rig
        .registry
        .import(
            &sampled,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            Some(0),
            &[],
        )
        .unwrap();
    let sampled_r0 = rig
        .registry
        .view(
            sampled_key,
            TextureRange::single(0, 0, wgpu::TextureAspect::All),
            0,
        )
        .unwrap();
    let keys = rig.registry.finish_imports();
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let owner = FrameOwner::new(payload, &authority);
    let r1 = registry_for_owner(keys.clone(), rig, &vertex, &sampled, &owner);
    let leased_view = r1
        .view(
            sampled_key,
            TextureRange::single(0, 0, wgpu::TextureAspect::All),
            0,
        )
        .unwrap();
    let draw = leased_draw(&rig.device, &r1, &leased_view, &vertex);
    let declared = if leased_declaration {
        leased_view
    } else {
        sampled_r0
    };
    let mut pass = rig.pass("lease memo");
    std::sync::Arc::make_mut(&mut pass.uses).push(ResourceUse::read(declared, UseKind::Sampled));
    let mut operation = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: vec![draw].into(),
        },
    );
    operation.buffers = reads(&[], &[&vertex]).into();
    Scenario {
        r1,
        keys,
        operation,
        owner,
        vertex,
        sampled,
    }
}

fn leased_draw(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    leased_view: &CheckedView,
    vertex: &BufferView,
) -> CheckedDraw {
    let group = sampled_group(device, registry, leased_view);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SAMPLED_SHADER.into()),
    });
    sampled_draw(device, &module, group, vertex.clone())
}

fn sampled_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lease memo sampled"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn sampled_group(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    leased_view: &CheckedView,
) -> CheckedBindings {
    CheckedBindings::build(
        device,
        registry,
        &[TextureBinding {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            view: leased_view.clone(),
            samples: 1,
            semantic: Semantic::Unspecified,
            kind: TextureBindingKind::Sampled(wgpu::TextureSampleType::Float { filterable: false }),
        }],
    )
    .unwrap()
}

/// Admits three times: the first is fresh, the second stores the memo, and the third
/// takes the reused path and checks the packet fresh.
fn warm(registry: &ResourceRegistry, device: &wgpu::Device, operation: &TypedOperation) {
    for _ in 0..3 {
        let (result, _) = admit_in(registry, device, vec![operation.clone()]);
        result.unwrap();
    }
}

#[test]
fn an_unleased_declaration_does_not_let_a_reused_packet_skip_a_dropped_lease() {
    let mut rig = noop_rig();
    let built = scenario(&mut rig, false);
    warm(&built.r1, &rig.device, &built.operation);

    // Precondition: the fourth admission reuses the operation and its packet.
    let (result, stats) = admit_in(&built.r1, &rig.device, vec![built.operation.clone()]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(stats.draws_packet_reused, 1);

    drop(built.owner);

    // The fresh-recording control refuses the expired lease on R0.
    let (control, _) = admit_in(
        &rig.registry,
        &rig.device,
        vec![fresh_recording(&built.operation)],
    );
    assert!(
        refused_lease(control),
        "fresh control must refuse the dropped lease"
    );

    // The reused operation must refuse the same way, not skip the binding's freshness.
    let (result, _) = admit_in(&rig.registry, &rig.device, vec![built.operation]);
    assert!(
        refused_lease(result),
        "reused admission must refuse the dropped lease"
    );
}

#[test]
fn an_unleased_declaration_does_not_let_a_reused_packet_skip_a_different_owner() {
    let mut rig = noop_rig();
    let built = scenario(&mut rig, false);
    warm(&built.r1, &rig.device, &built.operation);

    let authority = SubmissionAuthority::new(rig.queue.clone());
    let second_owner = FrameOwner::new((), &authority);
    let other = registry_for_owner(
        built.keys.clone(),
        &rig,
        &built.vertex,
        &built.sampled,
        &second_owner,
    );

    // The fresh-recording control refuses the binding's owner mismatch.
    let (control, _) = admit_in(&other, &rig.device, vec![fresh_recording(&built.operation)]);
    assert!(
        refused_identity(control),
        "fresh control must refuse the different owner"
    );

    // The reused operation must refuse the same way.
    let (result, _) = admit_in(&other, &rig.device, vec![built.operation]);
    assert!(
        refused_identity(result),
        "reused admission must refuse the different owner"
    );
}

#[test]
fn a_leased_declaration_keeps_the_warm_packet_memo() {
    let mut rig = noop_rig();
    let built = scenario(&mut rig, true);
    warm(&built.r1, &rig.device, &built.operation);

    let (result, stats) = admit_in(&built.r1, &rig.device, vec![built.operation]);
    result.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(stats.draws_packet_reused, 1);
}

fn replace_target(
    registry: &mut ResourceRegistry,
    device: &wgpu::Device,
    target: &wgpu::Texture,
    allocation: crate::contracts::AllocationKey,
) {
    let replacement = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("replacement lease-order target"),
        size: target.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: target.format(),
        usage: target.usage(),
        view_formats: &[],
    });
    registry.replace(allocation, &replacement).unwrap();
}

fn assert_lease_order(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    operation: TypedOperation,
    expected_lease: bool,
) {
    let (result, stats) = admit_in(registry, device, vec![operation]);
    if expected_lease {
        assert!(
            matches!(result, Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::Lease(worldrunner_render_gpu::submission::LeaseError::Expired)))
        );
    } else {
        assert!(
            matches!(result, Err(ContractError::Pass { source, .. }) if matches!(*source, ContractError::StaleAllocation(_)))
        );
    }
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(stats.operations_validated, 0);
}

#[test]
fn uncovered_expired_lease_keeps_existing_stale_target_error_order_on_both_registries() {
    let mut rig = noop_rig();
    let mut built = scenario(&mut rig, false);
    warm(&built.r1, &rig.device, &built.operation);
    let allocation = rig.target_view.allocation();
    replace_target(&mut built.r1, &rig.device, &rig.target, allocation);
    replace_target(&mut rig.registry, &rig.device, &rig.target, allocation);
    drop(built.owner);

    assert_lease_order(&built.r1, &rig.device, built.operation.clone(), true);
    assert_lease_order(&rig.registry, &rig.device, built.operation, false);
}

type LockProbe = Box<dyn Fn() -> bool + Send + Sync>;

/// Reports, when its frame owner's last lease goes, whether the recording's lock was free.
struct ReportsLock {
    probe: Arc<OnceLock<LockProbe>>,
    freed: mpsc::Sender<bool>,
}

impl Drop for ReportsLock {
    fn drop(&mut self) {
        let _ = self.freed.send(self.probe.get().is_some_and(|free| free()));
    }
}

#[test]
fn a_replaced_snapshot_frees_its_frame_owner_after_the_lock_is_released() {
    let mut rig = noop_rig();
    let probe = Arc::new(OnceLock::new());
    let (freed, reports) = mpsc::channel();
    let payload = ReportsLock {
        probe: Arc::clone(&probe),
        freed,
    };
    let built = scenario_owning(&mut rig, false, payload);
    let lock_is_free: LockProbe = Box::new(built.operation.recording.admitted_lock_probe());
    assert!(probe.set(lock_is_free).is_ok());
    warm(&built.r1, &rig.device, &built.operation);

    let pass = rig.pass("unleased replacement");
    let draw = rig
        .draw("fs_plain", Vec::new(), geometry(built.vertex.clone()))
        .unwrap();
    let mut replacement = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: vec![draw].into(),
        },
    );
    replacement.buffers = reads(&[], &[&built.vertex]).into();
    replacement.recording = built.operation.recording.clone();
    drop(built);
    assert_eq!(
        reports.try_recv(),
        Err(mpsc::TryRecvError::Empty),
        "the snapshot holds the last lease"
    );

    let (result, _) = admit_in(&rig.registry, &rig.device, vec![replacement.clone()]);
    result.unwrap();
    assert_eq!(reports.try_recv(), Ok(true), "freed with the lock released");
    let (again, stats) = admit_in(&rig.registry, &rig.device, vec![replacement]);
    again.unwrap();
    assert_eq!(stats.operations_reused, 1);
    assert_eq!(reports.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}
