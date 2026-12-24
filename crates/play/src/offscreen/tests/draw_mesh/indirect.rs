//! Mesh draws whose instance count a buffer holds: the five words of indexed draw args at byte 20
//! of a compute buffer, which a kernel writes on the device between draws or the script wrote
//! before the frame.
//!
//! The shader is the `instanced` shader of `buffers`: instance `i` fills the `i`th of the target's
//! four columns with the `i`th colour of the material's buffer, so the columns say how many
//! instances each draw made.

use worldrunner_world_simulation::graphics::ComputeBufferId;

use super::super::flush::{HEIGHT, scaling};
use super::super::kernels::{indirect_args_object, write_compute};
use super::super::support::{compute_buffer, dispatch};
use super::buffers::{FIRST, SECOND, THIRD, material_over, whole};
use super::{
    GREEN, MESH, Mat4, MaterialId, OffscreenWork, PlayerKernels, Skip, TargetRef, World,
    bind_and_clear, flush, flush_in, gpu, host, host_over, identity_view, record, scene, stored,
    target,
};

/// The byte of the args in the buffers of these tests.
const ARGS_AT: u64 = 20;
/// [`ARGS_AT`] as a byte index into the buffer data.
const ARGS_INDEX: usize = 20;

fn draw_indirect(world: &mut World, material: MaterialId, args: ComputeBufferId) {
    record(
        world,
        OffscreenWork::DrawMeshIndirect {
            mesh: MESH,
            matrix: Mat4::IDENTITY.to_cols_array(),
            material,
            submesh: 0,
            pass: -1,
            block: None,
            args,
            offset: ARGS_AT,
        },
    );
}

fn draw_counted(world: &mut World, material: MaterialId, instances: u32) {
    record(
        world,
        OffscreenWork::DrawMesh {
            mesh: MESH,
            matrix: Mat4::IDENTITY.to_cols_array(),
            material,
            submesh: 0,
            pass: -1,
            block: None,
            instances,
        },
    );
}

/// A buffer of 16 words whose args, at byte 20, make `count` instances of the one rectangle.
fn written_args(world: &mut World, count: u32) -> ComputeBufferId {
    let buffer = compute_buffer(world, 16);
    let words: Vec<u8> = [6_u32, count, 0, 0, 0]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    world
        .set_compute_buffer_data(buffer, ARGS_INDEX, &words)
        .unwrap();
    buffer
}

#[test]
fn a_draw_takes_its_count_from_the_args_the_script_wrote_and_keeps_its_place() {
    let (mut world, drawn) = scene();
    identity_view(&mut world);
    let (before, _) = material_over(&mut world, &[FIRST, SECOND, THIRD]);
    let (middle, _) = material_over(&mut world, &[SECOND, THIRD, FIRST]);
    let (after, _) = material_over(&mut world, &[THIRD, FIRST, SECOND]);
    let args = written_args(&mut world, 2);
    draw_counted(&mut world, before, 1);
    draw_indirect(&mut world, middle, args);
    draw_counted(&mut world, after, 1);

    let run = flush(&mut world, drawn, &stored([(MESH, whole())]));

    // The first draw puts FIRST in column 0, the indirect draw SECOND and THIRD in columns 0
    // and 1, and the last draw THIRD in column 0 again.
    assert_eq!(run.columns(), [THIRD, THIRD, GREEN, GREEN]);
    assert!(
        run.outcome.report.failures.is_empty(),
        "{:?}",
        run.outcome.report.failures
    );
    assert!(run.outcome.report.skipped.is_empty());
}

#[test]
fn a_buffer_destroyed_after_the_record_leaves_the_draw_out_and_the_draws_around_it_run() {
    let (mut world, drawn) = scene();
    identity_view(&mut world);
    let (before, _) = material_over(&mut world, &[FIRST, SECOND, THIRD]);
    let (gone, _) = material_over(&mut world, &[THIRD, FIRST, SECOND]);
    let (after, _) = material_over(&mut world, &[SECOND, THIRD, FIRST]);
    let args = written_args(&mut world, 3);
    draw_counted(&mut world, before, 1);
    draw_indirect(&mut world, gone, args);
    draw_counted(&mut world, after, 2);
    world.destroy_compute_buffer(args).unwrap();

    let run = flush(&mut world, drawn, &stored([(MESH, whole())]));

    assert_eq!(run.columns(), [SECOND, THIRD, GREEN, GREEN]);
    assert_eq!(run.outcome.report.skipped[&Skip::BufferUnavailable], 1);
}

#[test]
fn a_runtime_that_cannot_draw_indirectly_counts_the_draw_and_runs_the_later_ones() {
    let (mut world, drawn) = scene();
    identity_view(&mut world);
    let (indirect, _) = material_over(&mut world, &[FIRST, SECOND, THIRD]);
    let (later, _) = material_over(&mut world, &[THIRD, FIRST, SECOND]);
    let args = written_args(&mut world, 3);
    draw_indirect(&mut world, indirect, args);
    draw_counted(&mut world, later, 2);
    let directory = tempfile::tempdir().unwrap();
    let mut gpu = gpu();
    gpu.runtime.set_indirect_draws_supported(false);
    let mut host = host_over(gpu, PlayerKernels::new(directory.path()));

    let run = flush_in(&mut host, &mut world, drawn, &stored([(MESH, whole())]));

    assert_eq!(run.columns(), [THIRD, FIRST, GREEN, GREEN]);
    assert_eq!(run.outcome.report.skipped[&Skip::IndirectUnsupported], 1);
    assert!(
        run.outcome.report.failures.is_empty(),
        "{:?}",
        run.outcome.report.failures
    );
}

fn target_and_clear_heights(
    world: &mut World,
    heights: worldrunner_world_simulation::graphics::RenderTextureId,
) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(heights)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    record(
        world,
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value: [0.0, 0.0, 0.0, 1.0],
            depth_value: 1.0,
            stencil_value: 0,
        },
    );
}

fn scale_dispatch_and_draw(
    world: &mut World,
    kernel: worldrunner_world_simulation::graphics::ComputeShaderId,
    heights: worldrunner_world_simulation::graphics::RenderTextureId,
    args: ComputeBufferId,
    count: f32,
    material: MaterialId,
) {
    world
        .set_compute_property(
            kernel,
            None,
            worldrunner_world_simulation::graphics::PropertyValue::Vector(
                "_Scale".into(),
                [count, 0.0, 0.0, 0.0],
            ),
        )
        .unwrap();
    dispatch(world, kernel, (heights, args), [1, 1, 1]);
    draw_indirect(world, material, args);
}

#[test]
fn counts_a_kernel_writes_between_draws_of_one_buffer_decide_each_draw() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(
        directory.path(),
        "heights",
        vec![(1, indirect_args_object())],
    );
    let mut world = super::world();
    let heights = target(&mut world, HEIGHT);
    target_and_clear_heights(&mut world, heights);
    let kernel = scaling(&mut world);
    let args = compute_buffer(&mut world, 16);
    let drawn = target(&mut world, super::ARGB32);
    bind_and_clear(&mut world, drawn);
    identity_view(&mut world);
    let (first, _) = material_over(&mut world, &[FIRST, SECOND, THIRD]);
    let (second, _) = material_over(&mut world, &[SECOND, THIRD, FIRST]);
    let (third, _) = material_over(&mut world, &[THIRD, FIRST, SECOND]);
    for (count, material) in [(3.0_f32, first), (0.0, second), (1.0, third)] {
        scale_dispatch_and_draw(&mut world, kernel, heights, args, count, material);
    }
    let mut host = host(PlayerKernels::new(directory.path()));

    let run = flush_in(&mut host, &mut world, drawn, &stored([(MESH, whole())]));

    // The first draw made three instances, the second none, the third one: column 0 is the
    // third draw's, columns 1 and 2 the first draw's.
    assert_eq!(run.columns(), [THIRD, SECOND, THIRD, GREEN]);
    assert!(
        run.outcome.report.failures.is_empty(),
        "{:?}",
        run.outcome.report.failures
    );
    assert!(run.outcome.report.skipped.is_empty());
    // The args buffer is written once, by the last dispatch's read-back, and nothing else is.
    assert_eq!(run.outcome.writes.len(), 1);
    assert_eq!(run.outcome.writes[0].id, args);
}
