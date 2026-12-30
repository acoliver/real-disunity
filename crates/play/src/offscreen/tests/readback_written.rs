//! The synchronous flush reads back only the buffers a dispatch could write, on a real adapter
//! (lavapipe in CI).
//!
//! `Scale` reads `_Input` as a read-only storage buffer and writes `_Result`; `Bump` writes
//! `_Input`. Every expected value comes from the numbers the test puts into the input.

use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, ComputeKernel, ComputeShaderId, ShaderSource, WorldComputeShader,
};

use super::flush::host;
use super::kernels::compute_bytes::{Binding, Kernel, Variant};
use super::kernels::{code, shader_bytes, write_compute};
use super::support::{compute_buffer, world};
use super::volumes::{failures, flush};

const SCALE: &str = "
@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@compute @workgroup_size(2, 2, 1) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.y * 2u + id.x;
    result[at] = input[at] * 2.0;
}";

const BUMP: &str = "
@group(0) @binding(0) var<storage, read_write> input: array<f32>;
@compute @workgroup_size(2, 2, 1) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.y * 2u + id.x;
    input[at] = input[at] + 1.0;
}";

/// Elements of the small result and of the input the tests grow.
const RESULT: u32 = 4;
const INPUT: u32 = 64 * 1024;
const VALUES: [f32; 4] = [1.0, 2.0, 3.0, 4.0];

fn read_only(name: &str, binding: u32) -> Binding {
    Binding {
        name: name.to_owned(),
        slot: binding,
        sampler: None,
        dimension: None,
    }
}

fn scale_variant() -> Variant {
    let mut variant = Variant::new(&code(SCALE), [2, 2, 1]);
    variant.buffers = vec![read_only("_Input", 0)];
    variant.writable = vec![Binding::writable("_Result", 1)];
    variant
}

fn bump_variant() -> Variant {
    let mut variant = Variant::new(&code(BUMP), [2, 2, 1]);
    variant.writable = vec![Binding::writable("_Input", 0)];
    variant
}

fn world_shader(world: &mut World) -> ComputeShaderId {
    let kernel = |name: &str| ComputeKernel {
        name: name.into(),
        thread_group_size: Some([2, 2, 1]),
    };
    world
        .create_compute_shader(WorldComputeShader {
            name: "readback".into(),
            source: ShaderSource {
                file: "readback".into(),
                path_id: 1,
            },
            kernels: vec![kernel("Scale"), kernel("Bump")],
            generation: 0,
        })
        .unwrap()
}

fn host_with_kernels(directory: &std::path::Path) -> super::super::flush::OffscreenHost {
    let kernels = vec![
        Kernel::single("Scale", scale_variant()),
        Kernel::single("Bump", bump_variant()),
    ];
    write_compute(
        directory,
        "readback",
        vec![(1, shader_bytes("Readback", kernels))],
    );
    host(directory)
}

/// A world holding a shader, an input of `input` elements that starts with `VALUES`, and a
/// result buffer.
fn setup(input: u32) -> (World, ComputeShaderId, ComputeBufferId, ComputeBufferId) {
    let mut world = world();
    let shader = world_shader(&mut world);
    let source = compute_buffer(&mut world, input);
    let bytes: Vec<u8> = VALUES
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    world.set_compute_buffer_data(source, 0, &bytes).unwrap();
    let result = compute_buffer(&mut world, RESULT);
    (world, shader, source, result)
}

fn scale(
    world: &mut World,
    shader: ComputeShaderId,
    (source, result): (ComputeBufferId, ComputeBufferId),
) {
    world
        .bind_compute_buffer(shader, 0, "_Input".into(), source)
        .unwrap();
    world
        .bind_compute_buffer(shader, 0, "_Result".into(), result)
        .unwrap();
    world.dispatch_compute(shader, 0, [1, 1, 1]).unwrap();
}

fn bump(world: &mut World, shader: ComputeShaderId, source: ComputeBufferId) {
    world
        .bind_compute_buffer(shader, 1, "_Input".into(), source)
        .unwrap();
    world.dispatch_compute(shader, 1, [1, 1, 1]).unwrap();
}

fn leading(world: &World, buffer: ComputeBufferId) -> Vec<f32> {
    world.compute_buffer(buffer).unwrap().contents[..16]
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect()
}

/// Checks the scaled result and staged bytes before returning the submission count.
fn scaled(input: u32) -> u64 {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with_kernels(directory.path());
    let (mut world, shader, source, result) = setup(input);
    scale(&mut world, shader, (source, result));

    let before = host.authority().submitted_serial();
    let outcome = flush(&mut host, &mut world);
    let submitted = host.authority().submitted_serial() - before;

    assert!(failures(&outcome).is_empty(), "{:?}", failures(&outcome));
    assert_eq!(leading(&world, result), [2.0, 4.0, 6.0, 8.0]);
    assert_eq!(
        host.game_buffer_readbacks(),
        [1, 4 * RESULT as usize],
        "an input of {input} elements stays on the GPU"
    );
    submitted
}

#[test]
fn a_flush_stages_only_the_buffer_the_kernel_writes_whatever_the_size_of_its_read_only_input() {
    let submitted = [INPUT, 4 * INPUT].map(scaled);
    assert_eq!(submitted, [1, 1], "the dispatch includes its readback");
}

#[test]
fn a_read_only_input_is_not_uploaded_again_by_the_next_flush() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with_kernels(directory.path());
    let (mut world, shader, source, result) = setup(INPUT);
    scale(&mut world, shader, (source, result));
    flush(&mut host, &mut world);

    scale(&mut world, shader, (source, result));
    flush(&mut host, &mut world);

    assert_eq!(
        host.game_buffer_uploads(),
        [0, 1],
        "only the result the first flush wrote is uploaded"
    );
    assert_eq!(leading(&world, result), [2.0, 4.0, 6.0, 8.0]);
}

#[test]
fn a_buffer_one_dispatch_reads_and_another_writes_comes_back_in_either_order() {
    let submitted = [false, true].map(|bump_first| {
        let directory = tempfile::tempdir().unwrap();
        let mut host = host_with_kernels(directory.path());
        let (mut world, shader, source, result) = setup(INPUT);
        if bump_first {
            bump(&mut world, shader, source);
            scale(&mut world, shader, (source, result));
        } else {
            scale(&mut world, shader, (source, result));
            bump(&mut world, shader, source);
        }

        let before = host.authority().submitted_serial();
        let outcome = flush(&mut host, &mut world);
        let serial_delta = host.authority().submitted_serial() - before;

        assert!(failures(&outcome).is_empty(), "{:?}", failures(&outcome));
        assert_eq!(
            leading(&world, source),
            [2.0, 3.0, 4.0, 5.0],
            "{bump_first}"
        );
        let expected = if bump_first {
            [4.0, 6.0, 8.0, 10.0]
        } else {
            [2.0, 4.0, 6.0, 8.0]
        };
        assert_eq!(leading(&world, result), expected, "{bump_first}");
        assert_eq!(host.game_buffer_readbacks()[0], 2, "{bump_first}");
        serial_delta
    });
    assert_eq!(submitted, [2, 2], "the last dispatch includes both copies");
}
