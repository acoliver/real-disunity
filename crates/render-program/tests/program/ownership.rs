//! What keeps the renderer's reservation and the runtime's accounted bytes held: live
//! resources, admitted draws that can still be recorded, and the frames that retain the arena.

use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::submission::{LeaseError, PreparedFrame};
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::unity::runtime::{
    BoundResource, DispatchRequest, DrawRequest, Geometry, ProgramArena, ProgramRuntime,
    TargetHandle,
};

use crate::arena::{ARENA, Draw, admit, admit_geometry, arena_runtime, draw, prepare};
use crate::common::{Form, Gpu};
use crate::compute::kernel_program;
use crate::patch::state;
use crate::surface::{Surface, pixel, read};

const RGBA8: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The renderer's configuration, which counts the arenas it reserved while they are held.
struct Renderer {
    configuration: Configuration<()>,
    limits: wgpu::Limits,
}

impl Renderer {
    fn new(gpu: &Gpu) -> Self {
        let limits = gpu.device.limits();
        let configuration = Configuration::new(
            &gpu.authority,
            (),
            AllocationSet::default(),
            &limits,
            AllocationBudget(1 << 20),
        )
        .unwrap();
        Self {
            configuration,
            limits,
        }
    }

    fn arena(&mut self, runtime: &ProgramRuntime) -> ProgramArena {
        let reservation = self
            .configuration
            .reserve::<()>(&self.limits, ProgramRuntime::arena_allocations(ARENA), None)
            .unwrap();
        runtime.open_arena(reservation).unwrap()
    }

    /// Bytes the renderer counts as reserved now.
    fn held(&self) -> u64 {
        self.configuration.resident_bytes(&self.limits).unwrap()
    }
}

fn refill(runtime: &mut ProgramRuntime) -> Result<(), ProgramError> {
    let all = vec![0; usize::try_from(ARENA).unwrap()];
    runtime.create_buffer("refill", &all).map(|_| ())
}

fn release(runtime: &mut ProgramRuntime, draw: &Draw) {
    assert!(runtime.release_buffer(draw.input.buffer).unwrap());
    for binding in &draw.bindings {
        let worldrunner_render_program::runtime::Resource::Buffer(buffer) = binding.resource else {
            panic!("the patch binds buffers only");
        };
        assert!(runtime.release_buffer(buffer).unwrap());
    }
}

#[test]
fn a_retired_arena_keeps_the_renderers_reservation_until_the_runtimes_resources_are_gone() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let mut arena = renderer.arena(&runtime);
    let reserved = renderer.held();
    assert_eq!(reserved, ARENA);
    let buffer = runtime.create_buffer("live", &[0; 16]).unwrap();

    arena.retire().unwrap();
    assert_eq!(
        renderer.held(),
        reserved,
        "a live buffer still counts against the reservation"
    );
    assert_eq!(
        runtime.create_buffer("late", &[0; 16]).unwrap_err(),
        ProgramError::Lease(LeaseError::Expired),
        "nothing new is admitted once the reservation is being given back"
    );

    assert!(runtime.release_buffer(buffer).unwrap());
    runtime.collect();
    assert_eq!(renderer.held(), 0, "the last resource gave it back");
}

#[test]
fn a_dropped_arena_keeps_the_renderers_reservation_until_the_runtimes_resources_are_gone() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let reserved = renderer.held();
    let buffer = runtime.create_buffer("live", &[0; 16]).unwrap();

    drop(arena);
    assert_eq!(renderer.held(), reserved);
    assert_eq!(
        runtime.create_buffer("late", &[0; 16]).unwrap_err(),
        ProgramError::Lease(LeaseError::Expired)
    );

    assert!(runtime.release_buffer(buffer).unwrap());
    runtime.collect();
    assert_eq!(renderer.held(), 0);
}

#[test]
fn a_reservation_with_nothing_live_is_given_back_when_the_arena_retires() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let mut arena = renderer.arena(&runtime);
    arena.retire().unwrap();
    assert_eq!(renderer.held(), 0);
}

#[test]
fn an_arena_is_refused_by_name_on_a_runtime_that_allocated_before_it_and_the_reservation_goes_back()
{
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let early = runtime.create_buffer("before the arena", &[0; 16]).unwrap();
    let reservation = renderer
        .configuration
        .reserve::<()>(
            &renderer.limits,
            ProgramRuntime::arena_allocations(ARENA),
            None,
        )
        .unwrap();
    assert_eq!(renderer.held(), ARENA);

    assert_eq!(
        runtime.open_arena(reservation).unwrap_err(),
        ProgramError::ArenaAfterAllocations { live: 16 }
    );
    assert_eq!(
        renderer.held(),
        0,
        "no arena covers the live buffer, so the refused reservation was not kept for it"
    );
    assert_eq!(runtime.live_bytes(), 16, "the refusal left the buffer live");

    assert!(runtime.release_buffer(early).unwrap());
    runtime.collect();
    let mut arena = renderer.arena(&runtime);
    assert_eq!(renderer.held(), ARENA, "an empty runtime takes an arena");
    arena.retire().unwrap();
    assert_eq!(renderer.held(), 0);
}

#[test]
fn a_second_arena_opens_over_allocations_the_first_covers() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let first = renderer.arena(&runtime);
    let buffer = runtime.create_buffer("under the first", &[0; 16]).unwrap();

    drop(first);
    let mut second = renderer.arena(&runtime);
    assert_eq!(
        renderer.held(),
        2 * ARENA,
        "the first arena's reservation stays for the live buffer"
    );
    second.retire().unwrap();
    assert!(runtime.release_buffer(buffer).unwrap());
    runtime.collect();
    assert_eq!(renderer.held(), 0);
}

#[test]
fn a_newer_arena_does_not_end_what_an_older_one_admitted() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let first = renderer.arena(&runtime);
    let second = renderer.arena(&runtime);
    drop(first);
    runtime
        .create_buffer("under the second", &[0; 16])
        .expect("the runtime allocates under the arena that is still open");
    drop(second);
}

#[test]
fn released_resources_stay_counted_while_an_admitted_draw_can_still_use_them() {
    let gpu = Gpu::new();
    let (mut runtime, arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let surface = Surface::new(&gpu.device, RGBA8);

    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let admitted = admit(&mut runtime, &frame, &arena, &draw).unwrap();
    frame.finish().cancel();
    release(&mut runtime, &draw);
    runtime.collect();
    assert!(
        matches!(refill(&mut runtime), Err(ProgramError::OverBudget { .. })),
        "the buffers the admitted draw holds are still counted"
    );

    // The draw is still valid in a later frame.
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    admitted.retain(&frame).unwrap();
    let mut pass = surface.open(&mut frame);
    admitted.record(&mut pass);
    drop(pass);
    let readback = surface.copy_color(&gpu.device, &mut frame);
    frame.finish().submit().unwrap().index().unwrap();
    let bytes = read(&gpu.device, &readback);
    assert_eq!(pixel(&bytes, 32, 32), [0, 255, 0, 255]);

    drop(admitted);
    runtime.collect();
    refill(&mut runtime).expect("the completed frame and the dropped admission freed the bytes");
}

#[test]
fn a_draw_dropped_while_its_frame_is_unsubmitted_is_counted_until_that_frame_completes() {
    let gpu = Gpu::new();
    let (mut runtime, arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let surface = Surface::new(&gpu.device, RGBA8);

    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let admitted = admit(&mut runtime, &frame, &arena, &draw).unwrap();
    frame.finish().cancel();
    // Only the admission holds the bytes now.
    release(&mut runtime, &draw);
    runtime.collect();

    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    admitted.retain(&frame).unwrap();
    let mut pass = surface.open(&mut frame);
    admitted.record(&mut pass);
    drop(pass);
    drop(admitted);
    runtime.collect();
    assert!(
        matches!(refill(&mut runtime), Err(ProgramError::OverBudget { .. })),
        "the frame that recorded the draw holds the bytes while its use is pending"
    );
    let readback = surface.copy_color(&gpu.device, &mut frame);
    frame.finish().submit().unwrap().index().unwrap();

    let bytes = read(&gpu.device, &readback);
    assert_eq!(pixel(&bytes, 32, 32), [0, 255, 0, 255]);
    runtime.collect();
    refill(&mut runtime).expect("the frame completed, so nothing holds the bytes");
}

#[test]
fn a_cancelled_frame_gives_back_the_bytes_of_a_draw_dropped_while_it_recorded() {
    let gpu = Gpu::new();
    let (mut runtime, arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let before = gpu.authority.submitted_serial();

    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let admitted = admit(&mut runtime, &frame, &arena, &draw).unwrap();
    drop(admitted);
    frame.finish().cancel();
    assert_eq!(
        gpu.authority.submitted_serial(),
        before,
        "nothing was submitted"
    );

    release(&mut runtime, &draw);
    runtime.collect();
    refill(&mut runtime).expect("a cancelled frame used nothing, so nothing holds the bytes");
}

#[test]
fn a_draw_dropped_under_configuration_exclusion_gives_back_its_bytes() {
    let gpu = Gpu::new();
    let (mut runtime, arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let admitted = admit(&mut runtime, &frame, &arena, &draw).unwrap();
    frame.finish().cancel();
    release(&mut runtime, &draw);

    // Configuration exclusion refuses replacement exactly as a recording frame does.
    let exclusion = gpu.authority.try_configuration().unwrap();
    drop(admitted);
    drop(exclusion);
    runtime.collect();
    refill(&mut runtime).expect("no frame used the draw, so dropping it freed the bytes");
}

#[test]
fn a_prepared_draw_that_outlives_its_runtime_keeps_the_renderers_bytes_until_its_frame_completes() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let draw = draw(&mut runtime);
    let prepared = prepare(&mut runtime, &draw);
    release(&mut runtime, &draw);
    runtime.collect();
    drop(arena);
    drop(runtime);
    assert_eq!(
        renderer.held(),
        ARENA,
        "the prepared draw still holds its buffers"
    );

    let surface = Surface::new(&gpu.device, RGBA8);
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    prepared.retain(&frame).unwrap();
    let mut pass = surface.open(&mut frame);
    worldrunner_render_program::record::ProgramPass::new(&mut pass).record(
        &prepared,
        &worldrunner_render_program::record::DrawOffsets::NONE,
    );
    drop(pass);
    drop(prepared);
    assert_eq!(
        renderer.held(),
        ARENA,
        "the frame that recorded the draw holds the bytes after the draw and the runtime are gone"
    );
    let readback = surface.copy_color(&gpu.device, &mut frame);
    frame.finish().submit().unwrap().index().unwrap();

    let bytes = read(&gpu.device, &readback);
    assert_eq!(pixel(&bytes, 32, 32), [0, 255, 0, 255]);
    assert_eq!(renderer.held(), 0, "the completed frame freed the bytes");
}

#[test]
fn a_dropped_arena_fails_the_retain_of_a_frame_that_already_holds_it() {
    let gpu = Gpu::new();
    let (mut runtime, arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let admitted = admit(&mut runtime, &frame, &arena, &draw).unwrap();
    drop(arena);
    assert_eq!(
        admitted.retain(&frame).unwrap_err(),
        ProgramError::Lease(LeaseError::Expired),
        "the frame's own retention of the arena does not hide that it is gone"
    );
}

#[test]
fn admission_refuses_ranges_past_the_bound_buffers_by_name_and_admits_nothing() {
    let gpu = Gpu::new();
    let (mut runtime, mut arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let frame = gpu.authority.begin(&gpu.device).unwrap();
    // The patch's buffer holds six 12-byte vertices; a seventh would end at byte 84.
    let past = admit_geometry(
        &mut runtime,
        &frame,
        (&arena, &draw),
        Geometry::Vertices { first: 0, count: 7 },
    );
    assert_eq!(
        past.unwrap_err(),
        ProgramError::VertexRangePastBuffer {
            slot: 0,
            needed: 84,
            have: 72
        }
    );
    let overflow = admit_geometry(
        &mut runtime,
        &frame,
        (&arena, &draw),
        Geometry::Vertices {
            first: u32::MAX,
            count: 1,
        },
    );
    assert_eq!(
        overflow.unwrap_err(),
        ProgramError::DrawRangeOverflow {
            first: u32::MAX,
            count: 1
        }
    );
    frame.finish().cancel();
    arena
        .retire()
        .expect("a refused admission did not retain the arena");
}

fn new_target(runtime: &mut ProgramRuntime) -> TargetHandle {
    runtime
        .create_render_target("target", [1, 1], RGBA8, Some(DEPTH))
        .unwrap()
}

/// Records the patch as an immediate draw into `target` and returns the finished frame.
fn record_immediate(
    gpu: &Gpu,
    runtime: &mut ProgramRuntime,
    draw: &Draw,
    target: TargetHandle,
) -> PreparedFrame {
    let state = state();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    runtime
        .draw(
            &mut frame,
            &DrawRequest {
                program: &draw.patch.program,
                state: &state,
                front_face: wgpu::FrontFace::Cw,
                target,
                vertex_inputs: std::slice::from_ref(&draw.input),
                bindings: &draw.bindings,
                geometry: Geometry::Vertices { first: 0, count: 6 },
            },
        )
        .unwrap();
    frame.finish()
}

#[test]
fn the_buffers_of_an_immediate_draw_cannot_be_released_while_its_frame_is_unsubmitted() {
    let gpu = Gpu::new();
    let (mut runtime, _arena) = arena_runtime(&gpu);
    let draw = draw(&mut runtime);
    let target = new_target(&mut runtime);
    let frame = record_immediate(&gpu, &mut runtime, &draw, target);
    assert!(
        matches!(
            runtime.release_buffer(draw.input.buffer),
            Err(ProgramError::Busy(_))
        ),
        "an unsubmitted frame may use the buffer, so its serial is not known yet"
    );

    let before = gpu.authority.submitted_serial();
    frame.submit().unwrap().index().unwrap();
    assert_eq!(gpu.authority.submitted_serial(), before + 1);
    assert!(
        runtime.release_buffer(draw.input.buffer).unwrap(),
        "the buffer is released once the frame has been submitted"
    );
}

#[test]
fn an_immediate_draws_bytes_stay_counted_through_its_frame_after_the_runtime_is_gone() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let draw = draw(&mut runtime);
    let target = new_target(&mut runtime);
    let frame = record_immediate(&gpu, &mut runtime, &draw, target);
    drop(arena);
    drop(runtime);
    assert_eq!(
        renderer.held(),
        ARENA,
        "the frame that recorded the draw holds the bytes while its use is pending"
    );

    frame.submit().unwrap().index().unwrap();
    assert_eq!(renderer.held(), ARENA, "submitted, not yet completed");
    gpu.authority.wait_submitted().unwrap();
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert_eq!(renderer.held(), 0, "the completed frame freed the bytes");
}

#[test]
fn a_cancelled_frame_gives_back_the_bytes_of_an_immediate_draw() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let draw = draw(&mut runtime);
    let target = new_target(&mut runtime);
    let frame = record_immediate(&gpu, &mut runtime, &draw, target);
    let before = gpu.authority.submitted_serial();
    drop(arena);
    drop(runtime);
    assert_eq!(renderer.held(), ARENA);

    frame.cancel();
    assert_eq!(
        gpu.authority.submitted_serial(),
        before,
        "nothing was submitted"
    );
    assert_eq!(renderer.held(), 0, "a cancelled frame used nothing");
}

#[test]
fn the_target_of_an_immediate_draw_stays_counted_through_its_frame_after_the_runtime_is_gone() {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let first = renderer.arena(&runtime);
    let target = new_target(&mut runtime);
    drop(first);
    // The target's bytes are reserved by the first arena and the draw's buffers by the second.
    let second = renderer.arena(&runtime);
    let draw = draw(&mut runtime);
    let frame = record_immediate(&gpu, &mut runtime, &draw, target);
    drop(second);
    drop(runtime);
    assert_eq!(
        renderer.held(),
        2 * ARENA,
        "the frame that drew into the target holds the first arena's reservation as well"
    );

    frame.submit().unwrap().index().unwrap();
    gpu.authority.wait_submitted().unwrap();
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert_eq!(renderer.held(), 0, "the completed frame freed both");
}

/// Releases a resource a recorded call used.
type Release = Box<dyn Fn(&mut ProgramRuntime) -> Result<bool, ProgramError>>;

/// A call recorded into a finished, unsubmitted frame, and what it used.
struct Recorded {
    frame: PreparedFrame,
    /// Descriptor bytes the runtime held just before the call.
    before: u64,
    release: Release,
}

/// Creates what one recording entry point uses in `runtime` and records the call into a frame.
/// A readback it makes is dropped unresolved.
type Record = fn(&Gpu, &mut ProgramRuntime) -> Recorded;

fn record_clear(gpu: &Gpu, runtime: &mut ProgramRuntime) -> Recorded {
    let target = new_target(runtime);
    let before = runtime.live_bytes();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    runtime
        .clear_target(&mut frame, target, [1.0; 4], 1.0)
        .unwrap();
    Recorded {
        frame: frame.finish(),
        before,
        release: Box::new(move |runtime| runtime.release_target(target)),
    }
}

fn record_dispatch(gpu: &Gpu, runtime: &mut ProgramRuntime) -> Recorded {
    let program = kernel_program(runtime, Form::Program);
    let uniform = runtime.create_buffer("params", &[0; 16]).unwrap();
    let source = runtime.create_buffer("source", &[0; 48]).unwrap();
    let result = runtime.create_buffer("result", &[0; 48]).unwrap();
    let before = runtime.live_bytes();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    runtime
        .dispatch(
            &mut frame,
            &DispatchRequest {
                program: &program,
                bindings: &[
                    BoundResource::buffer(0, 3, uniform),
                    BoundResource::buffer(0, 5, source),
                    BoundResource::buffer(0, 7, result),
                ],
                groups: [3, 1, 1],
            },
        )
        .unwrap();
    Recorded {
        frame: frame.finish(),
        before,
        release: Box::new(move |runtime| runtime.release_buffer(result)),
    }
}

fn record_read_buffer(gpu: &Gpu, runtime: &mut ProgramRuntime) -> Recorded {
    let buffer = runtime.create_buffer("data", &[0; 16]).unwrap();
    let before = runtime.live_bytes();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    drop(runtime.read_buffer(&mut frame, buffer).unwrap());
    Recorded {
        frame: frame.finish(),
        before,
        release: Box::new(move |runtime| runtime.release_buffer(buffer)),
    }
}

fn record_read_target(gpu: &Gpu, runtime: &mut ProgramRuntime) -> Recorded {
    let target = new_target(runtime);
    let before = runtime.live_bytes();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    drop(runtime.read_target(&mut frame, target).unwrap());
    Recorded {
        frame: frame.finish(),
        before,
        release: Box::new(move |runtime| runtime.release_target(target)),
    }
}

fn record_write(gpu: &Gpu, runtime: &mut ProgramRuntime) -> Recorded {
    let buffer = runtime.create_buffer("data", &[0; 16]).unwrap();
    let before = runtime.live_bytes();
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    runtime
        .write_buffer(&mut frame, buffer, 0, &[1, 2, 3, 4])
        .unwrap();
    Recorded {
        frame: frame.finish(),
        before,
        release: Box::new(move |runtime| runtime.release_buffer(buffer)),
    }
}

fn completes(gpu: &Gpu) {
    gpu.authority.wait_submitted().unwrap();
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

fn resources_are_busy_until_the_frame_is_submitted(record: Record) {
    let gpu = Gpu::new();
    let (mut runtime, _arena) = arena_runtime(&gpu);
    let recorded = record(&gpu, &mut runtime);
    assert!(
        matches!((recorded.release)(&mut runtime), Err(ProgramError::Busy(_))),
        "an unsubmitted frame may use the resource, so its serial is not known yet"
    );
    let before = gpu.authority.submitted_serial();
    recorded.frame.submit().unwrap().index().unwrap();
    assert_eq!(gpu.authority.submitted_serial(), before + 1);
    assert!(
        (recorded.release)(&mut runtime).unwrap(),
        "released once the frame has been submitted"
    );
}

fn bytes_stay_counted_through_the_frame_after_the_runtime_is_gone(record: Record) {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let recorded = record(&gpu, &mut runtime);
    drop(arena);
    drop(runtime);
    assert_eq!(
        renderer.held(),
        ARENA,
        "the frame that recorded the call holds the bytes while its use is pending"
    );

    recorded.frame.submit().unwrap().index().unwrap();
    assert_eq!(renderer.held(), ARENA, "submitted, not yet completed");
    completes(&gpu);
    assert_eq!(renderer.held(), 0, "the completed frame freed the bytes");
}

fn a_cancelled_frame_gives_the_bytes_back(record: Record) {
    let gpu = Gpu::new();
    let mut renderer = Renderer::new(&gpu);
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    let arena = renderer.arena(&runtime);
    let recorded = record(&gpu, &mut runtime);
    let before = gpu.authority.submitted_serial();
    drop(arena);
    drop(runtime);
    assert_eq!(renderer.held(), ARENA);

    recorded.frame.cancel();
    assert_eq!(
        gpu.authority.submitted_serial(),
        before,
        "nothing was submitted"
    );
    assert_eq!(renderer.held(), 0, "a cancelled frame used nothing");
}

/// Staging made by the call is counted by the runtime while its frame is pending, although the
/// caller dropped the readback.
fn staging_stays_counted_until_the_frame_completes(record: Record) {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let recorded = record(&gpu, &mut runtime);
    assert!(
        runtime.live_bytes() > recorded.before,
        "the unsubmitted frame holds the staging: {} bytes before the call, {} after",
        recorded.before,
        runtime.live_bytes()
    );
    recorded.frame.submit().unwrap().index().unwrap();
    assert!(runtime.live_bytes() > recorded.before, "submitted");
    completes(&gpu);
    runtime.collect();
    assert_eq!(runtime.live_bytes(), recorded.before, "completed");

    let again = record(&gpu, &mut runtime);
    again.frame.cancel();
    assert_eq!(
        runtime.live_bytes(),
        again.before,
        "a cancelled frame used no staging"
    );
}

macro_rules! entry_point {
    ($module:ident, $record:path) => {
        mod $module {
            use super::*;

            #[test]
            fn its_resources_cannot_be_released_while_its_frame_is_unsubmitted() {
                resources_are_busy_until_the_frame_is_submitted($record);
            }

            #[test]
            fn its_bytes_stay_counted_through_its_frame_after_the_runtime_is_gone() {
                bytes_stay_counted_through_the_frame_after_the_runtime_is_gone($record);
            }

            #[test]
            fn a_cancelled_frame_gives_back_its_bytes() {
                a_cancelled_frame_gives_the_bytes_back($record);
            }
        }
    };
}

entry_point!(clear_target, record_clear);
entry_point!(dispatch, record_dispatch);
entry_point!(read_buffer, record_read_buffer);
entry_point!(read_target, record_read_target);
entry_point!(write_buffer, record_write);

macro_rules! staging {
    ($module:ident, $record:path) => {
        #[test]
        fn $module() {
            staging_stays_counted_until_the_frame_completes($record);
        }
    };
}

staging!(
    a_dropped_buffer_readback_keeps_its_staging_counted_through_its_frame,
    record_read_buffer
);
staging!(
    a_dropped_target_readback_keeps_its_staging_counted_through_its_frame,
    record_read_target
);
staging!(
    a_recorded_write_keeps_its_staging_counted_through_its_frame,
    record_write
);
