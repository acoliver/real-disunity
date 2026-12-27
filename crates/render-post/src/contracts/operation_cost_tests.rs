use super::*;
use crate::contracts::binding_cost_tests::{checked_group, operation_list};
use crate::operations_draw_test_support::{Rig, geometry, quad, reads};

#[test]
fn executor_cost_compile_preserves_operation_and_draw_storage() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut rig = Rig::with_device(device, queue);
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    let pass = rig.pass("cost");
    let draw = rig
        .draw("fs_plain", Vec::new(), geometry(vertex.clone()))
        .unwrap();
    let mut operation = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: vec![draw].into(),
        },
    );
    operation.buffers = reads(&[], &[&vertex]).into();
    let operations = vec![operation];
    let before = storage(&operations);
    let compiled = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    let after = storage(compiled.operations());
    let copied = [before.0 != after.0, before.1 != after.1]
        .into_iter()
        .filter(|copied| *copied)
        .count();
    assert_eq!(copied, 0, "operation and draw vectors deep-copied");
}

#[test]
fn retired_compiled_operations_return_empty_operation_storage() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let rig = Rig::with_device(device, queue);
    let pass = rig.pass("recycle");
    let operations = vec![TypedOperation::new(pass.id, TypedWork::Raster(pass))];
    let capacity = operations.capacity();
    let mut compiled = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();

    let recycled = compiled.take_reusable_operations();

    assert!(recycled.is_empty());
    assert_eq!(recycled.capacity(), capacity);
}

fn storage(operations: &[TypedOperation]) -> (usize, usize) {
    let TypedWork::Draws { draws, .. } = &operations[0].work else {
        panic!("expected a draw operation");
    };
    (operations.as_ptr().addr(), draws.as_ptr().addr())
}

#[test]
fn executor_cost_validation_borrows_declared_lists() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let group = checked_group(&device, &mut registry);
    let [mut operation, _] = operation_list(&device, &group);
    let TypedWork::Compute { bindings, .. } = &mut operation.work else {
        panic!("expected compute");
    };
    bindings.clear();
    let mut textures = Versions::default();
    let mut buffers = BufferVersions::default();
    registry
        .validate_operation(&device, &operation, &mut textures, &mut buffers)
        .unwrap();
    let measured = allocation_counter::measure(|| {
        registry
            .validate_operation(&device, &operation, &mut textures, &mut buffers)
            .unwrap();
    });
    assert_eq!(
        measured.count_total, 0,
        "declared access list allocations ({} bytes)",
        measured.bytes_total
    );
}

#[test]
fn executor_cost_dynamic_layout_validation_allocates_nothing() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let group = checked_group(&device, &mut registry);
    let [operation, _] = operation_list(&device, &group);
    validate_dynamic_limits(&device, &operation).unwrap();
    let measured = allocation_counter::measure(|| {
        validate_dynamic_limits(&device, &operation).unwrap();
    });
    assert_eq!(
        measured.count_total, 0,
        "dynamic layout allocations ({} bytes)",
        measured.bytes_total
    );
}

#[test]
fn draw_operation_admission_allocations_stay_flat() {
    const PER_PACKET_SLACK: u64 = 8;
    use crate::{StageId, contracts::RasterId};
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut rig = Rig::with_device(device, queue);
    let vertex = rig.vertices(&quad([-1.0, 1.0]));
    let make = |rig: &Rig, n: u32, draws: bool| -> Vec<TypedOperation> {
        (0..n)
            .map(|i| {
                let mut pass = rig.pass("probe");
                pass.id = RasterId::new(StageId::new("probe", 0), i);
                if i > 0 {
                    let color = std::sync::Arc::make_mut(&mut pass.colors)[0]
                        .as_mut()
                        .unwrap();
                    color.view = rig
                        .registry
                        .view(
                            color.view.allocation(),
                            crate::contracts::TextureRange::single(0, 0, wgpu::TextureAspect::All),
                            i + 1,
                        )
                        .unwrap();
                    color.before = Some(i);
                    color.load = crate::AttachmentLoad::Load;
                }
                let mut op = if draws {
                    let draw = rig
                        .draw("fs_plain", Vec::new(), geometry(vertex.clone()))
                        .unwrap();
                    TypedOperation::new(
                        pass.id,
                        TypedWork::Draws {
                            pass,
                            draws: vec![draw].into(),
                        },
                    )
                } else {
                    TypedOperation::new(pass.id, TypedWork::Raster(pass))
                };
                if draws {
                    op.buffers = reads(&[], &[&vertex]).into();
                }
                op
            })
            .collect()
    };
    // A packet's admission may grow its schedule-wide storage a few times, but not once per
    // operation.
    for draws in [false, true] {
        let compile = |n: u32| {
            let ops = make(&rig, n, draws);
            allocation_counter::measure(|| {
                drop(rig.registry.compile_operations(&rig.device, ops).unwrap());
            })
            .count_total
        };
        // Process-wide scratch settles on the first large packet.
        compile(256);
        let [small, large] = [4, 256].map(compile);
        assert!(
            large <= small + PER_PACKET_SLACK,
            "admission allocations (draws: {draws}) grew from {small} at 4 operations to {large} at 256"
        );
    }
}
