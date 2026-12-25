//! Draws into the screen on a real adapter (lavapipe in CI): a command buffer binds the camera
//! target, clears it and draws a mesh over part of it, and the host reads the screen back as an
//! image with its rows top first.
//!
//! The shaders and meshes are those of the mesh draw tests. Every expected texel comes from the
//! clear colour and the rectangle drawn, with a channel value of 0 or 1 that any encoding keeps.

use std::path::Path;

use glam::Quat;
use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{RasterId, TypedOperation, TypedWork};
use worldrunner_render_program::offscreen::ExportWriter;
use worldrunner_scene_viewer::GAME_SCREEN;

use super::super::super::adapter::{OffscreenAdapter, Settling};
use super::super::super::compute::ComputeAdapter;
use super::super::super::flush::{FlushOutcome, OffscreenHost};
use super::super::super::frame::Settings;
use super::super::super::frame::Skip;
use super::super::super::kernels::PlayerKernels;
use super::super::super::pixels::REFUSED_NO_TEXTURE;
use super::super::super::screen::ScreenImage;
use super::super::gpu::SIDE;
use super::super::support::{object, render_texture};
use super::{
    ARGB32, BLUE, GREEN, MESH, Mat4, MaterialEdit, MaterialId, Meshes, OTHER_MESH, PropertyValue,
    RED, Rectangle, Shaders, Vec3, World, bind_and_clear, draw_mesh, flat, gpu, gpu_with_budget,
    identity_view, material, mesh_of, record, snapshot, stored, target, world,
};
use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentDesc, ComponentHandle};

/// The upper half of clip space, which is the top half of the picture.
const TOP: Rectangle = Rectangle {
    x: (-1.0, 1.0),
    y: (0.0, 1.0),
};
/// The right half of clip space.
const RIGHT: Rectangle = Rectangle {
    x: (0.0, 1.0),
    y: (-1.0, 1.0),
};

fn host_with(directory: &Path, screen: Option<[u32; 2]>) -> OffscreenHost {
    host_on(directory, screen, gpu())
}

/// As `host_with`, on a runtime that may hold `budget` bytes.
fn host_with_budget(directory: &Path, screen: [u32; 2], budget: u64) -> OffscreenHost {
    host_on(directory, Some(screen), gpu_with_budget(budget))
}

fn host_on(
    directory: &Path,
    screen: Option<[u32; 2]>,
    gpu: super::super::gpu::Gpu,
) -> OffscreenHost {
    let settings = Settings {
        light_modes: vec!["Alpha".to_owned()],
        screen,
        ..Settings::default()
    };
    OffscreenHost::new(
        gpu.runtime,
        gpu.arena,
        OffscreenAdapter::with_supply(Shaders, settings),
        ComputeAdapter::new(PlayerKernels::new(directory)),
    )
}

fn bind_screen(world: &mut World) {
    bind_screen_depth(world, None);
}

/// Binds the camera target for colour, with `depth` as the depth target.
fn bind_screen_depth(world: &mut World, depth: Option<TargetRef>) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::CameraTarget],
            depth,
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
}

fn clear_screen(world: &mut World, value: [f32; 4]) {
    clear(world, true, true, value);
}

/// Clears the bound target's colour and depth as `parts` say.
fn clear(world: &mut World, color: bool, depth: bool, value: [f32; 4]) {
    record(
        world,
        OffscreenWork::ClearRenderTarget {
            color,
            depth,
            stencil: false,
            value,
            depth_value: 1.0,
            stencil_value: 0,
        },
    );
}

fn flush(host: &mut OffscreenHost, world: &mut World, meshes: &Meshes) -> FlushOutcome {
    let snapshot = snapshot(world);
    let outcome = host.flush(&snapshot, meshes).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    assert!(
        outcome.report.skipped.is_empty(),
        "{:?}",
        outcome.report.skipped
    );
    outcome
}

/// The image's texels, row by row from the top.
fn rows(image: &ScreenImage) -> Vec<Vec<[u8; 4]>> {
    (0..image.height)
        .map(|y| (0..image.width).map(|x| image.pixel(x, y)).collect())
        .collect()
}

#[test]
fn a_draw_into_the_top_half_of_the_screen_reads_back_in_the_top_rows() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    identity_view(&mut world);
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);

    flush(&mut host, &mut world, &stored([(MESH, mesh_of(&[TOP]))]));
    assert!(host.screen_written());
    let image = host.read_screen(3).unwrap();

    assert_eq!((image.width, image.height, image.frame), (4, 4, 3));
    assert_eq!(
        rows(&image),
        [[RED; 4], [RED; 4], [GREEN; 4], [GREEN; 4]],
        "the picture's top rows hold what was drawn in the top half of clip space"
    );
    assert!(!host.screen_written(), "the read took what was written");
}

#[test]
fn a_later_flush_that_does_not_clear_keeps_what_the_earlier_one_left() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let meshes = stored([(MESH, mesh_of(&[TOP])), (OTHER_MESH, mesh_of(&[RIGHT]))]);
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let blue = flat(&mut world, [0.0, 0.0, 1.0, 1.0]);
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    identity_view(&mut world);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);
    flush(&mut host, &mut world, &meshes);
    host.read_screen(0).unwrap();

    bind_screen(&mut world);
    identity_view(&mut world);
    draw_mesh(&mut world, OTHER_MESH, Mat4::IDENTITY, blue, 0, -1);
    flush(&mut host, &mut world, &meshes);
    let image = host.read_screen(1).unwrap();

    let (top, bottom) = ([RED, RED, BLUE, BLUE], [GREEN, GREEN, BLUE, BLUE]);
    assert_eq!(rows(&image), [top, top, bottom, bottom]);
    assert_eq!(image.frame, 1);
}

#[test]
fn a_new_screen_size_makes_the_screen_again_at_that_size_and_empty() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    flush(&mut host, &mut world, &stored([]));
    assert_eq!(host.read_screen(0).unwrap().width, 4);

    host.set_screen(Some([2, 3]));
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 0.0, 1.0, 1.0]);
    flush(&mut host, &mut world, &stored([]));
    let image = host.read_screen(1).unwrap();

    assert_eq!((image.width, image.height), (2, 3));
    assert_eq!(rows(&image), [[BLUE; 2]; 3]);
}

#[test]
fn work_that_draws_elsewhere_does_not_write_the_screen() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let (mut world, _) = super::scene();
    flush(&mut host, &mut world, &stored([]));
    assert!(!host.screen_written());
}

#[test]
fn a_host_with_no_screen_has_none_to_read() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), None);
    let mut world = world();
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &stored([])).unwrap();
    assert!(!host.screen_written());
    assert_eq!(outcome.report.skipped.values().sum::<usize>(), 2);
    assert_eq!(host.read_screen(0), Err(REFUSED_NO_TEXTURE.to_owned()));
}

/// The translation that puts a draw behind one at the identity: the shaders' less-or-equal depth
/// test fails where the nearer draw wrote its depth.
fn behind() -> Mat4 {
    Mat4::from_translation(Vec3::new(0.0, 0.0, 0.5))
}

#[test]
fn a_draw_with_the_camera_target_as_depth_target_tests_against_the_screens_own_depth() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let meshes = stored([(MESH, mesh_of(&[TOP])), (OTHER_MESH, mesh_of(&[RIGHT]))]);
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let blue = flat(&mut world, [0.0, 0.0, 1.0, 1.0]);
    bind_screen_depth(&mut world, Some(TargetRef::CameraTarget));
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    identity_view(&mut world);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);
    draw_mesh(&mut world, OTHER_MESH, behind(), blue, 0, -1);

    flush(&mut host, &mut world, &meshes);
    let image = host.read_screen(0).unwrap();

    let bottom = [GREEN, GREEN, BLUE, BLUE];
    assert_eq!(
        rows(&image),
        [[RED; 4], [RED; 4], bottom, bottom],
        "the blue draw behind the red one is hidden where the red one wrote depth"
    );
}

#[test]
fn the_screens_depth_persists_to_a_later_flush_that_does_not_clear() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let meshes = stored([(MESH, mesh_of(&[TOP])), (OTHER_MESH, mesh_of(&[RIGHT]))]);
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let blue = flat(&mut world, [0.0, 0.0, 1.0, 1.0]);
    bind_screen_depth(&mut world, Some(TargetRef::CameraTarget));
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    identity_view(&mut world);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);
    flush(&mut host, &mut world, &meshes);
    host.read_screen(0).unwrap();

    bind_screen_depth(&mut world, Some(TargetRef::CameraTarget));
    identity_view(&mut world);
    draw_mesh(&mut world, OTHER_MESH, behind(), blue, 0, -1);
    flush(&mut host, &mut world, &meshes);
    let image = host.read_screen(1).unwrap();

    let bottom = [GREEN, GREEN, BLUE, BLUE];
    assert_eq!(rows(&image), [[RED; 4], [RED; 4], bottom, bottom]);
}

/// Binds `color` for colour and the camera target (the screen) for depth.
fn bind_screen_depth_under(world: &mut World, color: TargetRef) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![color],
            depth: Some(TargetRef::CameraTarget),
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
}

#[test]
fn a_clear_of_the_screens_depth_alone_does_not_write_its_colour() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    record(
        &mut world,
        OffscreenWork::SetRenderTarget {
            color: Vec::new(),
            depth: Some(TargetRef::CameraTarget),
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    bind_screen(&mut world);
    clear(&mut world, false, true, [0.0, 1.0, 0.0, 1.0]);

    flush(&mut host, &mut world, &stored([]));

    assert!(!host.screen_written());
}

#[test]
fn a_draw_into_another_colour_target_with_the_screen_as_depth_does_not_write_the_screen() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([SIDE, SIDE]));
    let mut world = world();
    let drawn = target(&mut world, ARGB32);
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    bind_screen_depth_under(&mut world, TargetRef::Render(drawn));
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    identity_view(&mut world);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);

    flush(&mut host, &mut world, &stored([(MESH, mesh_of(&[TOP]))]));

    assert!(!host.screen_written());
}

#[test]
fn a_flush_that_fails_after_a_submission_wrote_the_screen_still_marks_it_written() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    // No buffer holds the blocks the draw after the read packs, so the segment after the read
    // is refused; the clear before the read is its own segment and was submitted by then.
    host.set_constants_limit(8);
    let mut world = world();
    let asked = target(&mut world, ARGB32);
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    world.request_texture_pixels(asked, 0, 0, 1, 1).unwrap();
    bind_screen(&mut world);
    identity_view(&mut world);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, red, 0, -1);

    let snapshot = snapshot(&mut world);
    let before = host.authority().submitted_serial();
    let result = host.flush(&snapshot, &stored([(MESH, mesh_of(&[TOP]))]));

    let Err(error) = result else {
        panic!("the draw's segment must be refused");
    };
    assert!(error.to_string().contains("constants"), "{error}");
    assert_eq!(host.authority().submitted_serial(), before + 1);
    assert!(host.screen_written(), "the clear's segment was submitted");
    assert_eq!(
        host.read_screen(0).unwrap().rgba,
        [0, 255, 0, 255].repeat(16)
    );
}

#[test]
fn a_screen_taken_away_after_it_was_written_has_nothing_left_to_read() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    flush(&mut host, &mut world, &stored([]));
    assert!(host.screen_written());

    host.set_screen(None);

    assert!(!host.screen_written());
    assert_eq!(host.read_screen(1), Err(REFUSED_NO_TEXTURE.to_owned()));
}

/// The camera component of `world`, a camera set up alone.
fn camera(world: &mut World) -> ComponentHandle {
    let object = object(world, 0, Vec3::ZERO, Quat::IDENTITY);
    world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap()
}

#[test]
fn a_camera_that_names_a_missing_screen_unbinds_the_target_so_a_later_clear_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), None);
    let mut world = world();
    let drawn = target(&mut world, ARGB32);
    bind_and_clear(&mut world, drawn);
    let camera = camera(&mut world);
    record(
        &mut world,
        OffscreenWork::SetupCamera {
            camera,
            view: Mat4::IDENTITY.to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
            target: TargetRef::CameraTarget,
            buffers: None,
            bind_targets: true,
        },
    );
    clear_screen(&mut world, [0.0, 0.0, 1.0, 1.0]);
    let request = world.request_texture_pixels(drawn, 0, 0, 1, 1).unwrap();

    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &stored([])).unwrap();
    outcome.apply(&mut world).unwrap();

    assert_eq!(outcome.report.skipped.get(&Skip::UnboundTarget), Some(&1));
    assert_eq!(
        world.take_texture_pixels(request),
        Some(vec![0.0, 1.0, 0.0, 1.0]),
        "the clear that was refused left the texture green"
    );
}

/// Two flushes of a world, the second of which no longer names a render texture the first drew.
fn flushes_that_leave_an_unnamed_texture(host: &mut OffscreenHost) {
    let mut world = world();
    let large = render_texture(&mut world, [32, 32]);
    bind_and_clear(&mut world, large);
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    flush(host, &mut world, &stored([]));
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 0.0, 1.0, 1.0]);
    flush(host, &mut world, &stored([]));
    host.settle();
}

#[test]
fn a_screen_read_with_no_room_for_its_copy_takes_it_from_a_render_texture_no_snapshot_names() {
    let directory = tempfile::tempdir().unwrap();
    let mut roomy = host_with(directory.path(), Some([4, 4]));
    flushes_that_leave_an_unnamed_texture(&mut roomy);
    let held = roomy.live_bytes();

    // A budget of exactly what the flushes hold leaves nothing for the copy the read stages.
    let mut host = host_with_budget(directory.path(), [4, 4], held);
    flushes_that_leave_an_unnamed_texture(&mut host);
    let image = host.read_screen(2).unwrap();

    assert_eq!(rows(&image), [[BLUE; 4]; 4]);
}

#[test]
fn a_resized_screen_read_before_any_clear_holds_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    bind_screen(&mut world);
    clear_screen(&mut world, [0.0, 1.0, 0.0, 1.0]);
    flush(&mut host, &mut world, &stored([]));
    host.read_screen(0).unwrap();

    host.set_screen(Some([2, 3]));
    bind_screen(&mut world);
    clear(&mut world, false, true, [0.0, 1.0, 0.0, 1.0]);
    flush(&mut host, &mut world, &stored([]));
    let image = host.read_screen(1).unwrap();

    assert_eq!((image.width, image.height), (2, 3));
    assert_eq!(rows(&image), [[[0; 4]; 2]; 3]);
}

/// A red material whose draws write the colour channels `mask` names.
fn masked(world: &mut World, mask: f32) -> MaterialId {
    let id = material(world, "checked_writes", [1.0, 0.0, 0.0, 1.0], [0.0; 4]);
    set_mask(world, id, mask);
    id
}

fn set_mask(world: &mut World, material: MaterialId, mask: f32) {
    let value = PropertyValue::Float("_ColorMask".into(), mask);
    world
        .edit_material(material, MaterialEdit::Property(value))
        .unwrap();
}

/// Draws the mesh under [`MESH`] into the bound target with the first pass of `material`.
fn draw_first_pass(world: &mut World, material: MaterialId) {
    identity_view(world);
    draw_mesh(world, MESH, Mat4::IDENTITY, material, 0, 0);
}

#[test]
fn a_flushed_draw_writes_the_screen_only_when_its_colour_write_mask_is_not_empty() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let meshes = stored([(MESH, mesh_of(&[TOP]))]);
    let mut world = world();
    let red = masked(&mut world, 0.0);
    bind_screen(&mut world);
    draw_first_pass(&mut world, red);
    flush(&mut host, &mut world, &meshes);
    assert!(!host.screen_written());

    set_mask(&mut world, red, 15.0);
    bind_screen(&mut world);
    draw_first_pass(&mut world, red);
    flush(&mut host, &mut world, &meshes);
    assert!(host.screen_written());
}

/// What a viewer's frame offers for the screen, admitted as the viewer admits it.
struct Offered {
    /// The draws the packet holds.
    draws: usize,
    /// The operation that clears a colour.
    clear: Option<RasterId>,
    exported: bool,
    written: bool,
    writer: Option<RasterId>,
}

fn draw_count(operations: &[TypedOperation]) -> usize {
    operations
        .iter()
        .map(|operation| match &operation.work {
            TypedWork::Draws { draws, .. } => draws.len(),
            _ => 0,
        })
        .sum()
}

fn colour_clear(operations: &[TypedOperation]) -> Option<RasterId> {
    let clears = |operation: &&TypedOperation| {
        matches!(&operation.work, TypedWork::Draws { pass, .. }
            if pass.colors.iter().flatten()
                .any(|colour| matches!(colour.load, AttachmentLoad::ClearColor(_))))
    };
    operations.iter().find(clears).map(|operation| operation.id)
}

fn offer(host: &mut OffscreenHost, world: &mut World) -> Offered {
    let snapshot = snapshot(world);
    let meshes = stored([(MESH, mesh_of(&[TOP]))]);
    let frame = host
        .frame((&snapshot).into(), &meshes, Settling::Poll, &[])
        .unwrap();
    let mut operations = frame.built.unwrap().operations;
    let draws = draw_count(operations.operations());
    let clear = colour_clear(operations.operations());
    let exported = host.export_screen(&mut operations).unwrap();
    host.frame_submitted();
    let (screen, _) = host.screen_texture().unwrap();
    let runtime = host.runtime_mut();
    let (device, authority) = (runtime.device().clone(), runtime.authority().clone());
    let encoder = authority.begin(&device).unwrap();
    let admitted = operations.admit(&encoder).unwrap();
    Offered {
        draws,
        clear,
        exported,
        written: host.screen_written(),
        writer: admitted
            .export_writer(GAME_SCREEN, &screen)
            .map(ExportWriter::operation),
    }
}

/// A viewer's frame of the commands `record_commands` records with the screen bound.
fn offered(record_commands: impl FnOnce(&mut World)) -> Offered {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with(directory.path(), Some([4, 4]));
    let mut world = world();
    bind_screen(&mut world);
    record_commands(&mut world);
    offer(&mut host, &mut world)
}

/// A draw that planning leaves out: its scissor holds no texel.
fn draw_outside_the_scissor(world: &mut World) {
    let red = flat(world, [1.0, 0.0, 0.0, 1.0]);
    record(
        world,
        OffscreenWork::EnableScissor {
            rect: [2.0, 2.0, 0.0, 3.0],
        },
    );
    draw_first_pass(world, red);
}

#[test]
fn a_frame_whose_only_screen_draw_writes_no_colour_does_not_export_the_screen() {
    let frame = offered(|world| {
        let hidden = masked(world, 0.0);
        draw_first_pass(world, hidden);
    });

    assert_eq!(frame.draws, 1);
    assert!(!frame.exported);
    assert!(!frame.written);
}

#[test]
fn a_frame_whose_only_screen_draw_is_left_out_does_not_export_the_screen() {
    let frame = offered(draw_outside_the_scissor);

    assert_eq!(frame.draws, 0);
    assert!(!frame.exported);
    assert!(!frame.written);
}

/// The viewer refuses a packet that exports the screen with no checked writer.
#[test]
fn a_frame_with_every_screen_draw_left_out_offers_no_export_without_a_writer() {
    let frame = offered(draw_outside_the_scissor);

    assert_eq!(frame.exported, frame.writer.is_some());
}

#[test]
fn a_clear_stays_the_exported_writer_past_a_draw_that_writes_no_colour() {
    let frame = offered(|world| {
        clear_screen(world, [0.0, 1.0, 0.0, 1.0]);
        let hidden = masked(world, 0.0);
        draw_first_pass(world, hidden);
    });

    assert!(frame.exported);
    assert!(frame.written);
    assert!(frame.clear.is_some());
    assert_eq!(frame.writer, frame.clear);
}

#[test]
fn a_frame_that_draws_into_the_screen_exports_it_with_its_writer() {
    let frame = offered(|world| {
        let red = flat(world, [1.0, 0.0, 0.0, 1.0]);
        draw_first_pass(world, red);
    });

    assert_eq!(frame.draws, 1);
    assert!(frame.exported);
    assert!(frame.written);
    assert!(frame.writer.is_some());
}
