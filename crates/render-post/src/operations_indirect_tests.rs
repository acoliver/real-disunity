//! An indexed draw may take its element and instance counts from a buffer, named by an indirect
//! view. The contract checks the view, its version and its exclusivity like any other buffer read,
//! and a count a dispatch or copy wrote is the count that is drawn.
use super::operations_draw_test_support::{BLACK, GREEN, Rig, pixel, quad};
use super::operations_tests::{id, underlying};
use crate::contracts::*;
use wgpu::util::DeviceExt;

const INSTANCED: &str = "
@vertex fn vs(@location(0) p: vec2<f32>, @builtin(instance_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(p.x * 0.25 + (-0.75 + 0.5 * f32(i)), p.y, 0.0, 1.0);
}
@fragment fn fs_plain() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }";
const WRITE_ARGS: &str = "
@group(0) @binding(0) var<storage, read_write> args: array<u32>;
@compute @workgroup_size(1) fn main() { args[5] = 6u; args[6] = 3u; args[7] = 0u; args[8] = 0u; args[9] = 0u; }";

const ARGS_BYTES: u64 = 64;

fn noop() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::with_device(device, queue)
}

/// A quad's vertices, a `u16` index buffer that numbers them, and a persistent buffer for args.
struct Scene {
    stream: BufferView,
    indices: BufferView,
    args: AllocationKey,
}

fn scene(rig: &mut Rig, args_usage: wgpu::BufferUsages) -> Scene {
    let stream = rig.vertices(&quad([-1.0, 1.0]));
    let indices = rig
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("indirect fixture indices"),
            contents: &(0_u16..6).flat_map(u16::to_le_bytes).collect::<Vec<_>>(),
            usage: wgpu::BufferUsages::INDEX,
        });
    let indices = rig.import(&indices);
    let args = rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indirect fixture args"),
        size: ARGS_BYTES,
        usage: args_usage,
        mapped_at_creation: false,
    });
    let args = rig
        .registry
        .import_buffer(&args, ResourceLifetime::PersistentMutable, Some(0))
        .unwrap();
    Scene {
        stream,
        indices,
        args,
    }
}

fn args_usage() -> wgpu::BufferUsages {
    wgpu::BufferUsages::INDIRECT
        | wgpu::BufferUsages::STORAGE
        | wgpu::BufferUsages::COPY_DST
        | wgpu::BufferUsages::COPY_SRC
}

fn geometry(scene: &Scene, indirect: Option<BufferView>) -> DrawGeometry {
    DrawGeometry {
        vertex_buffers: vec![scene.stream.clone()],
        index: Some(IndexBinding {
            view: scene.indices.clone(),
            format: wgpu::IndexFormat::Uint16,
        }),
        elements: 0..6,
        base_vertex: 0,
        instances: 0..1,
        indirect,
    }
}

fn view(rig: &Rig, scene: &Scene, range: std::ops::Range<u64>, version: u32) -> BufferView {
    rig.registry
        .buffer_view(scene.args, range, version)
        .unwrap()
}

/// The 20 bytes at offset 20, as a view at `version`.
fn args(rig: &Rig, scene: &Scene, version: u32) -> BufferView {
    view(rig, scene, 20..40, version)
}

fn draw_operation(rig: &Rig, scene: &Scene, geometry: DrawGeometry) -> TypedOperation {
    let draw = rig.draw("fs_plain", vec![], geometry.clone()).unwrap();
    declared(rig, scene, draw, geometry.indirect)
}

/// The operation of `draw` declaring the stream, the indices and the args view it reads.
fn declared(
    rig: &Rig,
    scene: &Scene,
    draw: CheckedDraw,
    indirect: Option<BufferView>,
) -> TypedOperation {
    let mut operation = TypedOperation::new(
        id("indirect draw"),
        TypedWork::Draws {
            pass: rig.pass("indirect draw"),
            draws: vec![draw].into(),
        },
    );
    operation.buffers = vec![
        BufferUse::read(scene.stream.clone(), BufferUseKind::Vertex),
        BufferUse::read(scene.indices.clone(), BufferUseKind::Index),
    ]
    .into();
    std::sync::Arc::make_mut(&mut operation.buffers)
        .extend(indirect.map(|view| BufferUse::read(view, BufferUseKind::Indirect)));
    operation
}

/// A dispatch writing five words of draw args at word 5 of the buffer, publishing version 1.
fn writer(rig: &Rig, scene: &Scene) -> TypedOperation {
    let whole = view(rig, scene, 0..ARGS_BYTES, 1);
    let bindings = CheckedBindings::build_with_buffers(
        &rig.device,
        &rig.registry,
        &[],
        &[BufferBinding {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            view: whole.clone(),
            kind: BufferBindingKind::Storage(AccessMode::ReadWrite),
            dynamic_offset: None,
        }],
    )
    .unwrap();
    let layout = rig
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &[Some(bindings.layout())],
            ..Default::default()
        });
    let module = rig
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(WRITE_ARGS.into()),
        });
    let pipeline = crate::compute_pipeline(
        &rig.device,
        crate::ComputeDescriptor {
            label: None,
            layout: &layout,
            module: &module,
            entry: "main",
            constants: &[],
        },
    );
    let mut operation = TypedOperation::new(
        id("args writer"),
        TypedWork::Compute {
            pipeline,
            bindings: vec![(0, bindings)],
            workgroups: [1, 1, 1],
        },
    );
    operation.buffers = vec![BufferUse::read_write(whole, 0, BufferUseKind::Storage)].into();
    operation
}

fn refusal(rig: &Rig, operations: Vec<TypedOperation>) -> ContractError {
    underlying(
        rig.registry
            .compile_operations(&rig.device, operations)
            .err()
            .unwrap(),
    )
}

#[test]
fn a_dispatch_writing_the_args_then_an_indirect_draw_reading_them_is_accepted() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let write = writer(&rig, &scene);
    let draw = draw_operation(&rig, &scene, geometry(&scene, Some(args(&rig, &scene, 1))));
    assert!(
        rig.registry
            .compile_operations(&rig.device, vec![write, draw])
            .is_ok()
    );
}

#[test]
fn the_last_twenty_bytes_of_the_buffer_are_valid_args() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let last = view(&rig, &scene, ARGS_BYTES - 20..ARGS_BYTES, 0);
    let draw = draw_operation(&rig, &scene, geometry(&scene, Some(last)));
    assert!(
        rig.registry
            .compile_operations(&rig.device, vec![draw])
            .is_ok()
    );
}

#[test]
fn args_in_a_buffer_without_indirect_usage_are_refused() {
    let mut rig = noop();
    let scene = scene(
        &mut rig,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    );
    let geometry = geometry(&scene, Some(args(&rig, &scene, 0)));
    assert!(matches!(
        rig.draw("fs_plain", vec![], geometry).err(),
        Some(ContractError::Binding(_))
    ));
}

#[test]
fn args_at_an_offset_that_is_not_a_multiple_of_four_are_refused() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let geometry = geometry(&scene, Some(view(&rig, &scene, 22..42, 0)));
    assert!(matches!(
        rig.draw("fs_plain", vec![], geometry).err(),
        Some(ContractError::Binding(_))
    ));
}

#[test]
fn args_of_another_size_than_twenty_bytes_are_refused() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    for range in [20..36, 20..44, 0..ARGS_BYTES] {
        let geometry = geometry(&scene, Some(view(&rig, &scene, range, 0)));
        assert!(matches!(
            rig.draw("fs_plain", vec![], geometry).err(),
            Some(ContractError::Range(_))
        ));
    }
}

#[test]
fn a_range_past_the_end_of_the_buffer_cannot_be_named_as_args() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    assert!(matches!(
        rig.registry
            .buffer_view(scene.args, ARGS_BYTES - 16..ARGS_BYTES + 4, 0),
        Err(ContractError::Range(_))
    ));
}

#[test]
fn indirect_args_need_an_indexed_draw() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let mut geometry = geometry(&scene, Some(args(&rig, &scene, 0)));
    geometry.index = None;
    assert_eq!(
        rig.draw("fs_plain", vec![], geometry).err(),
        Some(ContractError::Pipeline)
    );
}

#[test]
fn indirect_args_cannot_come_with_a_stream_that_steps_per_instance() {
    const ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x2];
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let buffers = [Some(wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRIBUTES,
    })];
    let mut descriptor = rig.pipeline("fs_plain", None);
    descriptor.vertex.buffers = &buffers;
    let geometry = geometry(&scene, Some(args(&rig, &scene, 0)));
    assert_eq!(
        CheckedDraw::with_geometry(&rig.device, &descriptor, vec![], geometry).err(),
        Some(ContractError::Pipeline)
    );
}

#[test]
fn args_read_at_a_version_a_dispatch_has_replaced_are_a_producer_error() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let write = writer(&rig, &scene);
    let draw = draw_operation(&rig, &scene, geometry(&scene, Some(args(&rig, &scene, 0))));
    assert!(matches!(
        refusal(&rig, vec![write, draw]),
        ContractError::Producer(_)
    ));
}

#[test]
fn args_in_a_replaced_allocation_are_stale() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let draw = draw_operation(&rig, &scene, geometry(&scene, Some(args(&rig, &scene, 0))));
    let replacement = rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: ARGS_BYTES,
        usage: args_usage(),
        mapped_at_creation: false,
    });
    rig.registry
        .replace_buffer(scene.args, &replacement)
        .unwrap();
    assert!(matches!(
        refusal(&rig, vec![draw]),
        ContractError::StaleAllocation(_)
    ));
}

#[test]
fn an_indirect_read_the_operation_does_not_declare_is_a_binding_error() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let indirect = args(&rig, &scene, 0);
    let draw = rig
        .draw("fs_plain", vec![], geometry(&scene, Some(indirect)))
        .unwrap();
    let operation = declared(&rig, &scene, draw, None);
    assert!(matches!(
        refusal(&rig, vec![operation]),
        ContractError::Binding(_)
    ));
}

#[test]
fn args_the_same_operation_writes_as_storage_are_a_buffer_usage_error() {
    let mut rig = noop();
    let scene = scene(&mut rig, args_usage());
    let mut operation = draw_operation(&rig, &scene, geometry(&scene, Some(args(&rig, &scene, 0))));
    std::sync::Arc::make_mut(&mut operation.buffers).push(BufferUse::read_write(
        view(&rig, &scene, 0..ARGS_BYTES, 1),
        0,
        BufferUseKind::Storage,
    ));
    assert!(matches!(
        refusal(&rig, vec![operation]),
        ContractError::BufferUsage(_)
    ));
}

/// Draws the quad as many instances as the args say, one clip-space column per instance.
fn draw_with_count(rig: &mut Rig, scene: &Scene, count: u32) -> Vec<u8> {
    let bytes: Vec<u8> = [6_u32, count, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let source = rig
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("indirect fixture source"),
            contents: &bytes,
            usage: wgpu::BufferUsages::COPY_SRC,
        });
    let source = rig.import(&source);
    let write = TypedOperation::new(
        id("args copy"),
        TypedWork::CopyBuffer {
            source,
            destination: args(rig, scene, 1),
        },
    );
    let module = rig
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(INSTANCED.into()),
        });
    let mut descriptor = rig.pipeline("fs_plain", None);
    descriptor.vertex.module = &module;
    descriptor.fragment.as_mut().unwrap().module = &module;
    let draw = CheckedDraw::with_geometry(
        &rig.device,
        &descriptor,
        vec![],
        geometry(scene, Some(args(rig, scene, 1))),
    )
    .unwrap();
    let operation = declared(rig, scene, draw, Some(args(rig, scene, 1)));
    rig.run(vec![write, operation])
}

#[test]
fn the_instances_drawn_are_the_count_the_args_buffer_holds() {
    let mut rig = Rig::new();
    let scene = scene(&mut rig, args_usage());
    for count in [3_u32, 0, 1] {
        let image = draw_with_count(&mut rig, &scene, count);
        for column in 0..4 {
            let expected = if column < count as usize {
                GREEN
            } else {
                BLACK
            };
            for row in 0..4 {
                assert_eq!(
                    pixel(&image, column, row),
                    expected,
                    "count {count} column {column}"
                );
            }
        }
    }
}
