use super::*;

mod fit;
mod receiver;
mod sampling;
mod validation;

fn descriptor(layers: u32, dimension: ReceiverDimension) -> DepthMapDescriptor<'static> {
    DepthMapDescriptor {
        label: Some("procedural test depth"),
        resolution: 17,
        layers,
        receiver_dimension: dimension,
        readback: true,
    }
}

fn census() -> worldrunner_render_gpu::census::MemoryCensus {
    worldrunner_render_gpu::census::MemoryCensus::new()
}

fn device() -> (wgpu::Device, wgpu::Queue) {
    device_with_limits(wgpu::Limits::default())
}

fn device_with_limits(limits: wgpu::Limits) -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(
        wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        }
        .with_env(),
    );
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("GPU tests require an adapter; configure a supported wgpu backend/device");
    eprintln!("shadow test adapter: {:?}", adapter.get_info());
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .expect("GPU test device is required")
}

fn depths(device: &wgpu::Device, readback: &DepthReadback) -> Vec<f32> {
    let (send, receive) = std::sync::mpsc::channel();
    readback
        .buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    receive
        .recv_timeout(std::time::Duration::from_secs(30))
        .unwrap()
        .unwrap();
    let mapped = readback.buffer.slice(..).get_mapped_range().unwrap();
    let mut values = Vec::new();
    for row in mapped.chunks_exact(readback.bytes_per_row as usize) {
        for texel in row[..readback.resolution as usize * 4].as_chunks::<4>().0 {
            values.push(f32::from_le_bytes(*texel));
        }
    }
    drop(mapped);
    readback.buffer.unmap();
    values
}

fn is_far(depth: f32) -> bool {
    depth.to_bits() == 1.0_f32.to_bits()
}

const TRIANGLE: &str = r"
@vertex fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let positions = array(vec2(-0.8, -0.8), vec2(0.8, -0.8), vec2(0.0, 0.8));
    return vec4(positions[vertex], 0.25, 1.0);
}
";

fn triangle_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("procedural triangle"),
        source: wgpu::ShaderSource::Wgsl(TRIANGLE.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    create_depth_pipeline(
        device,
        DepthPipelineDescriptor {
            label: None,
            layout: &layout,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            fragment: None,
            compare: wgpu::CompareFunction::Less,
            bias: wgpu::DepthBiasState::default(),
        },
    )
}

fn clear_layers(map: &DepthMap, encoder: &mut wgpu::CommandEncoder) {
    for layer in 0..map.layers() {
        drop(map.begin_layer_pass(encoder, layer, None).unwrap());
    }
}

fn copy_layers(
    map: &DepthMap,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
) -> Vec<DepthReadback> {
    (0..map.layers())
        .map(|layer| {
            map.copy_layer_to_readback(device, &census(), encoder, layer)
                .unwrap()
        })
        .collect()
}

fn assert_layer_coverage(device: &wgpu::Device, copies: &[DepthReadback], drawn_layer: u32) {
    for (layer, copy) in copies.iter().enumerate() {
        let values = depths(device, copy);
        assert_eq!(values.len(), 17 * 17);
        if layer <= drawn_layer as usize {
            assert!(values.iter().any(|&depth| (depth - 0.25).abs() < 0.00001));
            assert!(values.iter().any(|&depth| is_far(depth)));
            assert!(
                values
                    .iter()
                    .all(|&depth| is_far(depth) || (depth - 0.25).abs() < 0.00001)
            );
        } else {
            assert!(
                values.iter().all(|&depth| is_far(depth)),
                "draw leaked into layer {layer}"
            );
        }
    }
}

#[test]
fn single_and_four_layer_maps_clear_draw_and_read_independently() {
    let (device, queue) = device();
    let pipeline = triangle_pipeline(&device);
    for (layers, dimension) in [(1, ReceiverDimension::D2), (4, ReceiverDimension::D2Array)] {
        let map = DepthMap::new(&device, &census(), descriptor(layers, dimension)).unwrap();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        clear_layers(&map, &mut encoder);
        let clears = copy_layers(&map, &device, &mut encoder);
        queue.submit([encoder.finish()]);
        for readback in &clears {
            assert!(depths(&device, readback).into_iter().all(is_far));
        }
        for drawn_layer in 0..layers {
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let mut pass = map
                    .begin_layer_pass(&mut encoder, drawn_layer, None)
                    .unwrap();
                pass.set_pipeline(&pipeline);
                pass.draw(0..3, 0..1);
            }
            let copies = copy_layers(&map, &device, &mut encoder);
            queue.submit([encoder.finish()]);
            assert_layer_coverage(&device, &copies, drawn_layer);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        clear_layers(&map, &mut encoder);
        let resets = copy_layers(&map, &device, &mut encoder);
        queue.submit([encoder.finish()]);
        for reset in &resets {
            assert!(
                depths(&device, reset).into_iter().all(is_far),
                "clear-only pass retained stale depths"
            );
        }
    }
}

#[test]
fn gpu_requests_reject_invalid_allocation_layer_and_disabled_readback() {
    let (device, _queue) = device();
    let mut desc = descriptor(1, ReceiverDimension::D2Array);
    desc.resolution = 0;
    assert!(matches!(
        DepthMap::new(&device, &census(), desc),
        Err(DepthMapError::Resolution { .. })
    ));
    desc.resolution = 17;
    desc.readback = false;
    let map = DepthMap::new(&device, &census(), desc).unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(matches!(
        map.layer_view(1),
        Err(DepthMapError::LayerIndex { .. })
    ));
    assert!(matches!(
        map.copy_layer_to_readback(&device, &census(), &mut encoder, 1),
        Err(DepthMapError::LayerIndex { .. })
    ));
    assert!(matches!(
        map.begin_layer_pass(&mut encoder, 1, None),
        Err(DepthMapError::LayerIndex { .. })
    ));
    assert!(matches!(
        map.copy_layer_to_readback(&device, &census(), &mut encoder, 0),
        Err(DepthMapError::ReadbackDisabled)
    ));
}

#[test]
fn a_map_past_the_census_free_memory_is_refused_by_owner() {
    let (device, _queue) = device();
    let census = census();
    census.set_capacity(64);
    let refused = DepthMap::new(&device, &census, descriptor(1, ReceiverDimension::D2));
    assert!(matches!(refused, Err(DepthMapError::Memory(_))));
    assert_eq!(census.snapshot().total(), 0, "nothing was created");
}

#[test]
fn readback_limits_do_not_prevent_texture_allocation_or_rendering() {
    let copy_bytes = 256 * 17;
    let (device, queue) = device_with_limits(wgpu::Limits {
        max_buffer_size: copy_bytes - 1,
        ..wgpu::Limits::default()
    });
    assert_eq!(device.limits().max_buffer_size, copy_bytes - 1);
    let map = DepthMap::new(&device, &census(), descriptor(1, ReceiverDimension::D2)).unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    clear_layers(&map, &mut encoder);
    assert!(matches!(
        map.copy_layer_to_readback(&device, &census(), &mut encoder, 0),
        Err(DepthMapError::BufferLimit { required, limit })
            if required == copy_bytes && limit == copy_bytes - 1
    ));
    queue.submit([encoder.finish()]);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
}

#[test]
fn a_shadow_map_counts_in_the_census_until_it_drops() {
    let (device, _queue) = device();
    let census = census();
    let map = DepthMap::new(&device, &census, descriptor(1, ReceiverDimension::D2)).unwrap();
    // Depth32Float backing is 4 bytes per texel for a 17x17 single layer.
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::ShadowMap),
        17 * 17 * 4
    );
    drop(map);
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn a_shadow_readback_counts_in_the_census_until_it_drops() {
    let (device, _queue) = device();
    let census = census();
    let map = DepthMap::new(&device, &census, descriptor(1, ReceiverDimension::D2)).unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let copy = map
        .copy_layer_to_readback(&device, &census, &mut encoder, 0)
        .unwrap();
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Staging),
        256 * 17
    );
    drop(copy);
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Staging),
        0
    );
}

#[test]
fn a_readback_whose_rows_need_no_padding_is_tightly_packed() {
    let (device, queue) = device();
    let pipeline = triangle_pipeline(&device);
    let map = DepthMap::new(
        &device,
        &census(),
        DepthMapDescriptor {
            resolution: 64,
            ..descriptor(1, ReceiverDimension::D2)
        },
    )
    .unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = map.begin_layer_pass(&mut encoder, 0, None).unwrap();
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    let copy = map
        .copy_layer_to_readback(&device, &census(), &mut encoder, 0)
        .unwrap();
    queue.submit([encoder.finish()]);
    assert_eq!(copy.bytes_per_row, 256);
    assert_eq!(copy.buffer.size(), 256 * 64);
    let values = depths(&device, &copy);
    assert_eq!(values.len(), 64 * 64);
    assert!((values[32 * 64 + 32] - 0.25).abs() < 0.00001);
    for corner in [0, 63, 63 * 64, 63 * 64 + 63] {
        assert!(is_far(values[corner]), "corner texel {corner} was drawn");
    }
}

fn reserved_map(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    bytes: u64,
) -> DepthMap {
    use worldrunner_render_gpu::census::ResourceClass;

    census.set_capacity(bytes);
    let held = census
        .reserve(ResourceClass::ShadowMap, "directional shadow depth", bytes)
        .unwrap();
    assert_eq!(census.free(), Some(0));
    let map =
        DepthMap::from_reservation(device, &held, descriptor(1, ReceiverDimension::D2)).unwrap();
    assert_eq!(held.bytes(), 0);
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), bytes);
    assert_eq!(census.free(), Some(0));
    map
}

#[test]
fn copy_layer_readback_admission_boundary_is_exact_and_releases_on_drop() {
    use worldrunner_render_gpu::census::ResourceClass;

    let (device, queue) = device();
    let census = census();
    let map_bytes: u64 = 17 * 17 * 4;
    let map = reserved_map(&device, &census, map_bytes);
    let readback_bytes: u64 = 256 * 17;
    let baseline = census.snapshot();
    assert_eq!(baseline.total(), u128::from(map_bytes));
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    clear_layers(&map, &mut encoder);
    let refuse = |encoder: &mut wgpu::CommandEncoder, free| {
        let before = census.snapshot();
        let error = map
            .copy_layer_to_readback(&device, &census, encoder, 0)
            .unwrap_err();
        let DepthMapError::Memory(refusal) = error else {
            panic!("expected typed memory refusal, got {error:?}");
        };
        assert_eq!(refusal.class, ResourceClass::Staging);
        assert_eq!(refusal.owner, "shadow depth readback");
        assert_eq!(refusal.bytes, readback_bytes);
        assert_eq!(refusal.free, free);
        assert!(refusal.cause.is_none());
        assert_eq!(census.snapshot(), before);
        assert_eq!(census.free(), Some(free));
    };
    for free in [0, readback_bytes - 1] {
        census.set_capacity(map_bytes + free);
        refuse(&mut encoder, free);
    }
    census.set_capacity(map_bytes + readback_bytes);
    for _ in 0..2 {
        assert_eq!(census.free(), Some(readback_bytes));
        let copy = map
            .copy_layer_to_readback(&device, &census, &mut encoder, 0)
            .unwrap();
        assert_eq!(copy.bytes_per_row, 256);
        assert_eq!(copy.buffer.size(), readback_bytes);
        assert_eq!(
            census.snapshot().get(ResourceClass::Staging),
            readback_bytes
        );
        refuse(&mut encoder, 0);
        queue.submit([encoder.finish()]);
        let values = depths(&device, &copy);
        assert_eq!(values.len(), 289);
        assert!(values.into_iter().all(is_far));
        drop(copy);
        assert_eq!(census.snapshot(), baseline);
        encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    }
    drop(map);
    assert_eq!(census.snapshot().total(), 0);
}
