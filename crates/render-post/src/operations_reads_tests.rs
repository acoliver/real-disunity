//! Reads that happen after a list, in work the list does not contain, are checked against the
//! versions the list leaves behind.
use super::operations_tests::{device, id, underlying};
use crate::contracts::*;

struct Rig {
    device: wgpu::Device,
    /// Keeps the device's queue alive.
    queue: wgpu::Queue,
    registry: ResourceRegistry,
    source: AllocationKey,
    target: AllocationKey,
    untouched: AllocationKey,
}

fn texture(device: &wgpu::Device, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("reads fixture"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    })
}

impl Rig {
    fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let mut registry = ResourceRegistry::default();
        let mut import = |usage, initial| {
            registry
                .import(
                    &texture(&device, usage),
                    ResourceLifetime::FrameLocal,
                    Semantic::Unspecified,
                    initial,
                    &[],
                )
                .unwrap()
        };
        let source = import(wgpu::TextureUsages::COPY_SRC, Some(0));
        let sampled = wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING;
        let target = import(sampled, None);
        let untouched = import(sampled, Some(0));
        Self {
            device,
            queue,
            registry,
            source,
            target,
            untouched,
        }
    }

    fn new() -> Self {
        let (device, queue) = device();
        Self::from_device(device, queue)
    }

    /// CPU-only device: the report analyses never reach an adapter.
    fn noop() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        Self::from_device(device, queue)
    }

    fn view(&self, key: AllocationKey, version: u32) -> CheckedView {
        self.registry
            .view(
                key,
                TextureRange::single(0, 0, wgpu::TextureAspect::All),
                version,
            )
            .unwrap()
    }

    /// Copies the source into the target, taking the target to `version`.
    fn copy(&self, name: &'static str, version: u32) -> TypedOperation {
        self.copy_to(name, self.target, version)
    }

    fn copy_to(&self, name: &'static str, target: AllocationKey, version: u32) -> TypedOperation {
        TypedOperation::new(
            id(name),
            TypedWork::CopyTexture {
                source: TextureCopy::whole(self.view(self.source, 0)),
                destination: TextureCopy::whole(self.view(target, version)),
            },
        )
    }

    fn sampled(&self, key: AllocationKey, version: u32) -> ResourceUse {
        ResourceUse::read(self.view(key, version), UseKind::Sampled)
    }

    fn compile(
        &self,
        operations: &[TypedOperation],
        reads: &[ResourceUse],
    ) -> Result<CompiledOperations, ContractError> {
        self.registry.compile_operations_with_reads(
            &self.device,
            operations.to_vec(),
            reads.to_vec(),
        )
    }
}

#[test]
fn only_the_overwritten_copy_is_unused_with_a_trailing_read() {
    let rig = Rig::noop();
    let ops = [rig.copy("first", 1), rig.copy("last", 2)];
    let plan = rig.compile(&ops, &[rig.sampled(rig.target, 2)]).unwrap();
    assert_eq!(
        plan.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("first")]
    );
    assert!(
        plan.unused_outputs(&rig.registry, &[rig.target])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_later_read_of_what_the_list_wrote_is_accepted() {
    let rig = Rig::new();
    let operations = [rig.copy("copy", 1)];
    assert!(
        rig.compile(&operations, &[rig.sampled(rig.target, 1)])
            .is_ok()
    );
    assert!(rig.compile(&operations, &[]).is_ok());
}

#[test]
fn detached_texture_reads_have_an_explicit_dependency_node() {
    let rig = Rig::noop();
    let packet = rig
        .compile(
            &[rig.copy("copy", 1)],
            &[rig.sampled(rig.target, 1), rig.sampled(rig.untouched, 0)],
        )
        .unwrap();
    let graph = packet.dependency_graph();
    assert_eq!(graph.hazards.len(), 1);
    let edge = graph.hazards.first().unwrap();
    assert_eq!(
        (edge.from, edge.to, edge.allocation, edge.kind),
        (0, 1, rig.target, dependencies::Hazard::ReadAfterWrite)
    );
    assert!(graph.to_dot().contains("trailing reads"));
}

#[test]
fn contents_the_allocation_declares_initialized_can_be_read_without_a_writer() {
    let rig = Rig::new();
    assert!(
        rig.compile(&[], &[rig.sampled(rig.untouched, 0)]).is_ok(),
        "initial version 0"
    );
}

#[test]
fn a_later_read_without_a_producer_or_of_another_version_is_a_producer_error() {
    let rig = Rig::new();
    let operations = [rig.copy("copy", 1)];
    // The target has no initialized contents before the copy.
    assert!(matches!(
        rig.compile(&[], &[rig.sampled(rig.target, 0)])
            .err()
            .unwrap(),
        ContractError::Producer(_)
    ));
    // Nothing wrote version 2.
    assert!(matches!(
        rig.compile(&operations, &[rig.sampled(rig.target, 2)])
            .err()
            .unwrap(),
        ContractError::Producer(_)
    ));
}

#[test]
fn a_read_of_a_version_a_later_operation_replaced_is_stale() {
    let rig = Rig::new();
    let mut second = rig.copy("second copy", 2);
    second.id = id("second copy");
    let operations = [rig.copy("first copy", 1), second];
    assert!(matches!(
        rig.compile(&operations, &[rig.sampled(rig.target, 1)])
            .err()
            .unwrap(),
        ContractError::Producer(_)
    ));
    assert!(
        rig.compile(&operations, &[rig.sampled(rig.target, 2)])
            .is_ok()
    );
}

#[test]
fn only_sampled_reads_can_be_declared_and_they_need_the_usage() {
    let rig = Rig::new();
    let operations = [rig.copy("copy", 1)];
    let write = ResourceUse::write(rig.view(rig.target, 2), UseKind::Sampled);
    assert!(matches!(
        rig.compile(&operations, &[write]).err().unwrap(),
        ContractError::Binding(_)
    ));
    let copy = ResourceUse::read(rig.view(rig.source, 0), UseKind::Copy);
    assert!(matches!(
        rig.compile(&operations, &[copy]).err().unwrap(),
        ContractError::Binding(_)
    ));
    // The source texture was not created for sampling.
    assert!(matches!(
        rig.compile(&operations, &[rig.sampled(rig.source, 0)])
            .err()
            .unwrap(),
        ContractError::Binding(_)
    ));
}

#[test]
fn errors_in_the_operations_keep_their_pass() {
    let rig = Rig::new();
    let mut late = rig.copy("copy", 1);
    late.id = id("late copy");
    assert!(matches!(
        rig.compile(&[late.clone(), late], &[]).err().unwrap(),
        ContractError::Raster(_)
    ));
    let read_first = TypedOperation::new(
        id("read first"),
        TypedWork::CopyTexture {
            source: TextureCopy::whole(rig.view(rig.target, 0)),
            destination: TextureCopy::whole(rig.view(rig.untouched, 1)),
        },
    );
    assert!(matches!(
        underlying(rig.compile(&[read_first], &[]).err().unwrap()),
        ContractError::Producer(_)
    ));
}

#[test]
fn the_declared_reads_are_revalidated_when_the_list_is_encoded() {
    let mut rig = Rig::new();
    let compiled = rig.compile(&[], &[rig.sampled(rig.untouched, 0)]).unwrap();
    let mut encoder = rig
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(
        compiled
            .encode(&rig.registry, &mut encoder, None, |_, _| {})
            .is_ok()
    );
    let replacement = texture(
        &rig.device,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    rig.registry.replace(rig.untouched, &replacement).unwrap();
    assert!(matches!(
        compiled
            .encode(&rig.registry, &mut encoder, None, |_, _| {})
            .err()
            .unwrap(),
        ContractError::StaleAllocation(_)
    ));
}

#[test]
fn detached_consumer_extends_the_target_interval_only() {
    let rig = Rig::noop();
    let plan = rig
        .compile(&[rig.copy("copy", 1)], &[rig.sampled(rig.target, 1)])
        .unwrap();
    let report = plan.resource_intervals(&rig.registry).unwrap();
    assert_eq!(report.allocations[&rig.source].last, 0);
    assert_eq!(report.allocations[&rig.target].last, 1);
    assert_eq!(report.peak_live, 2);
    assert_eq!(report.disjoint_locals().count(), 0);
}
#[test]
fn noop_reports_reject_a_wrong_registry() {
    let rig = Rig::noop();
    let plan = rig
        .compile(&[rig.copy("copy", 1)], &[rig.sampled(rig.target, 1)])
        .unwrap();
    let foreign = ResourceRegistry::default();
    assert!(matches!(
        plan.unused_outputs(&foreign, &[]),
        Err(ContractError::StaleAllocation(_))
    ));
    assert!(matches!(
        plan.resource_intervals(&foreign),
        Err(ContractError::StaleAllocation(_))
    ));
    // The dependency graph is pure authored data: it never consults the registry.
    assert_eq!(plan.dependency_graph().hazards.len(), 1);
}

#[test]
fn noop_disjoint_intervals_exclude_leases_from_either_side() {
    use worldrunner_render_gpu::submission::{FrameOwner, SubmissionAuthority};

    let mut rig = Rig::noop();
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let owner = FrameOwner::new((), &authority);
    let leased = rig
        .registry
        .import_leased(
            &texture(&rig.device, wgpu::TextureUsages::COPY_DST),
            &owner.lease(),
            Semantic::Unspecified,
            None,
        )
        .unwrap();
    let scratch = rig
        .registry
        .import(
            &texture(&rig.device, wgpu::TextureUsages::COPY_DST),
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            None,
            &[],
        )
        .unwrap();
    let ops = [
        rig.copy("first scratch", 1),
        rig.copy_to("leased", leased, 1),
        rig.copy_to("last scratch", scratch, 1),
    ];
    let plan = rig.compile(&ops, &[]).unwrap();
    let report = plan.resource_intervals(&rig.registry).unwrap();
    assert!(rig.target < leased && leased < scratch);
    for (index, key) in [rig.target, leased, scratch].into_iter().enumerate() {
        let span = report.allocations[&key];
        assert_eq!((span.first, span.last), (index, index));
    }
    assert_eq!(
        report.disjoint_locals().collect::<Vec<_>>(),
        [(rig.target, scratch)]
    );
}

#[test]
fn noop_live_and_expired_lease_gate_the_reports() {
    use worldrunner_render_gpu::submission::{FrameOwner, LeaseError, SubmissionAuthority};

    let mut rig = Rig::noop();
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let mut owner = FrameOwner::new((), &authority);
    let leased = texture(&rig.device, wgpu::TextureUsages::COPY_DST);
    let key = rig
        .registry
        .import_leased(&leased, &owner.lease(), Semantic::Unspecified, None)
        .unwrap();
    rig.target = key;
    let ops = [
        rig.copy("first leased write", 1),
        rig.copy("second leased write", 2),
    ];
    let plan = rig.compile(&ops, &[]).unwrap();
    assert!(plan.resource_intervals(&rig.registry).is_ok());
    assert!(plan.unused_outputs(&rig.registry, &[]).unwrap().is_empty());
    let dot = plan.dependency_graph().to_dot();
    assert!(dot.contains(&format!(
        "WriteAfterWrite {}@{}",
        key.id(),
        key.generation()
    )));
    owner.retire().unwrap();
    let report = plan.resource_intervals(&rig.registry).unwrap_err();
    let unused = plan.unused_outputs(&rig.registry, &[]).unwrap_err();
    for error in [report, unused] {
        assert!(matches!(error, ContractError::Lease(LeaseError::Expired)));
    }
    assert_eq!(plan.dependency_graph().to_dot(), dot);
}

#[test]
fn noop_two_writers_then_a_detached_read_carry_both_raw_edges() {
    let rig = Rig::noop();
    let ops = [rig.copy("first", 1), rig.copy("second", 2)];
    let plan = rig.compile(&ops, &[rig.sampled(rig.target, 2)]).unwrap();
    let graph = plan.dependency_graph();
    let edges = graph
        .hazards
        .iter()
        .map(|edge| (edge.from, edge.to, edge.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        edges,
        [
            (0, 1, dependencies::Hazard::WriteAfterWrite),
            (0, 2, dependencies::Hazard::ReadAfterWrite),
            (1, 2, dependencies::Hazard::ReadAfterWrite),
        ]
    );
    assert!(
        graph
            .hazards
            .iter()
            .all(|edge| edge.allocation == rig.target)
    );
    assert!(graph.trailing_reads);
    assert_eq!(
        plan.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("first")]
    );
}

#[test]
fn noop_an_external_target_protects_both_writes() {
    let rig = Rig::noop();
    let ops = [rig.copy("first", 1), rig.copy("last", 2)];
    let plan = rig.compile(&ops, &[]).unwrap();
    assert_eq!(
        plan.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("first"), id("last")]
    );
    assert!(
        plan.unused_outputs(&rig.registry, &[rig.target])
            .unwrap()
            .is_empty()
    );
}

fn raster_operation(rig: &mut Rig) -> TypedOperation {
    let target = rig
        .registry
        .import(
            &texture(
                &rig.device,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            ),
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            None,
            &[],
        )
        .unwrap();
    let pass = RasterPass {
        id: id("raster"),
        colors: vec![Some(ColorAttachment {
            view: rig.view(target, 1),
            before: None,
            load: crate::AttachmentLoad::ClearColor(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
            resolve: None,
        })],
        depth: None,
        uses: Vec::new().into(),
        bindings: Vec::new(),
    };
    TypedOperation::new(id("raster"), TypedWork::Raster(pass))
}

#[test]
fn noop_a_known_unused_write_and_a_raw_raster_callback() {
    let mut rig = Rig::noop();
    let copy_only = rig.compile(&[rig.copy("first", 1)], &[]).unwrap();
    assert_eq!(
        copy_only.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("first")]
    );
    // Any raw raster callback blocks analysis because its effects could reach any write.
    let raster = raster_operation(&mut rig);
    let packet = rig.compile(&[rig.copy("first", 1), raster], &[]).unwrap();
    assert!(
        packet
            .unused_outputs(&rig.registry, &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn noop_exact_operation_ids_and_detached_reads_survive_all_analyses() {
    let rig = Rig::noop();
    let ops = [rig.copy("first", 1), rig.copy("last", 2)];
    let plan = rig.compile(&ops, &[rig.sampled(rig.target, 2)]).unwrap();
    let expected = [id("first"), id("last")];
    let detached = || {
        plan.trailing_reads()
            .iter()
            .map(|read| (read.view.allocation(), read.view.version()))
            .collect::<Vec<_>>()
    };
    assert_eq!(plan.ids().collect::<Vec<_>>(), expected);
    assert_eq!(plan.dependency_graph().operations, expected);
    assert_eq!(detached(), [(rig.target, 2)]);
    assert!(plan.unused_outputs(&rig.registry, &[]).is_ok());
    assert!(plan.resource_intervals(&rig.registry).is_ok());
    assert_eq!(plan.ids().collect::<Vec<_>>(), expected);
    assert_eq!(detached(), [(rig.target, 2)]);
}

#[test]
fn noop_operation_identity_includes_stage_name_level_and_occurrence() {
    let rig = Rig::noop();
    for count in [4, 256] {
        let mut operations: Vec<_> = (0..count)
            .map(|index| {
                let mut op = rig.copy("copy", index + 1);
                op.id.occurrence = index;
                op
            })
            .collect();
        operations[1].id = id("other");
        operations[2].id = id("copy");
        operations[2].id.stage.level = 1;
        let reads = [rig.sampled(rig.target, count)];
        let compiled = rig.compile(&operations, &reads).unwrap();
        assert!(compiled.ids().eq(operations.iter().map(|op| op.id)));

        let repeated = operations[0].id;
        operations.last_mut().unwrap().id = repeated;
        assert!(matches!(rig.compile(&operations, &reads),
            Err(ContractError::Raster(actual)) if actual == repeated));
    }
}
