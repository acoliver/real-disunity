//! Targets of several color textures: a `SetRenderTarget` that names them and a camera set up with
//! buffers. The worlds are synthetic; each test predicts the records and the reasons.

use std::path::PathBuf;

use glam::{Quat, Vec3};
use worldrunner_render_program::unity::offscreen::frame::{Attachment, Attachments, Clear, Record};
use worldrunner_world_simulation::graphics::{
    CameraBuffers, OffscreenWork, RenderTextureId, TargetRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentDesc, ComponentHandle, World};

use super::super::frame::{Adapted, Settings, Skip, adapt};
use super::super::ids;
use super::support::{available, object, render_texture, snapshot, world};
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};

fn run(world: &mut World) -> Adapted {
    let snapshot = snapshot(world);
    adapt(
        &snapshot,
        &available(&snapshot, 1, &[]),
        &Settings::default(),
    )
}

fn record(world: &mut World, work: OffscreenWork) {
    world.record_offscreen(work).unwrap();
}

fn target(color: &[TargetRef], depth: Option<TargetRef>) -> OffscreenWork {
    OffscreenWork::SetRenderTarget {
        color: color.to_vec(),
        depth,
        mip: 0,
        face: -1,
        slice: -1,
    }
}

fn clear_all() -> OffscreenWork {
    OffscreenWork::ClearRenderTarget {
        color: true,
        depth: true,
        stencil: false,
        value: [0.25, 0.5, 0.75, 1.0],
        depth_value: 1.0,
        stencil_value: 0,
    }
}

fn camera(world: &mut World) -> ComponentHandle {
    let object = object(world, 0, Vec3::ZERO, Quat::IDENTITY);
    world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap()
}

fn setup(
    camera: ComponentHandle,
    target: TargetRef,
    buffers: Option<CameraBuffers>,
) -> OffscreenWork {
    OffscreenWork::SetupCamera {
        camera,
        view: glam::Mat4::IDENTITY.to_cols_array(),
        projection: glam::Mat4::IDENTITY.to_cols_array(),
        target,
        buffers,
        bind_targets: true,
    }
}

fn whole(id: RenderTextureId) -> Attachment {
    Attachment {
        texture: ids::render_texture(id),
        mip: 0,
    }
}

fn clears(adapted: &Adapted) -> Vec<Attachments> {
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Clear { target, .. } => Some(target.clone()),
            _ => None,
        })
        .collect()
}

/// Four textures of one size: three to draw colors into and one for depth.
fn four(world: &mut World) -> [RenderTextureId; 4] {
    [(); 4].map(|()| render_texture(world, [8, 8]))
}

// The buffer overloads used by PipelineRenderTests select slice zero.
fn bind_buffers(world: &mut World, colors: &[RenderTextureId], depth: Option<TargetRef>) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: colors.iter().copied().map(TargetRef::Render).collect(),
            depth,
            mip: 0,
            face: -1,
            slice: 0,
        },
    );
}

#[test]
fn sequential_bindings_keep_order_depth_rules_and_retired_targets() {
    let mut world = world();
    let [first, second, depth] = [(); 3].map(|()| render_texture(&mut world, [16, 16]));
    for id in [second, depth] {
        let mut desc = *world.render_texture(id).unwrap();
        desc.depth_bits = 24;
        world.update_render_texture(id, desc).unwrap();
    }
    let camera = camera(&mut world);
    let buffers = CameraBuffers::new(&[first], Some(depth)).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    let separate = Some(TargetRef::Render(depth));
    bind_buffers(&mut world, &[first], separate);
    bind_buffers(&mut world, &[second, first], separate);
    record(&mut world, clear_all());

    // A direct default inherits depth. An explicit default in a command disables it.
    bind_buffers(&mut world, &[second, first], None);
    world.destroy_render_texture(depth).unwrap();
    record(&mut world, clear_all());
    bind_buffers(&mut world, &[first, second], Some(TargetRef::None));
    record(&mut world, clear_all());

    let adapted = run(&mut world);
    let mrt = |colors: [RenderTextureId; 2], depth: Option<RenderTextureId>| Attachments {
        colors: colors.map(whole).to_vec(),
        depth: depth.map(whole),
    };
    assert_eq!(
        clears(&adapted),
        [
            mrt([second, first], Some(depth)),
            mrt([second, first], Some(second)),
            mrt([first, second], None),
        ]
    );
    assert!(
        adapted.report.skipped.is_empty(),
        "{:?}",
        adapted.report.skipped
    );
    check_depth_retirement(&mut world, &adapted, first, second, depth);
}

fn check_depth_retirement(
    world: &mut World,
    adapted: &Adapted,
    first: RenderTextureId,
    second: RenderTextureId,
    depth: RenderTextureId,
) {
    let retired = ids::render_texture(depth);
    assert!(
        adapted
            .frame
            .render_textures
            .iter()
            .any(|spec| spec.id == retired && spec.depth_bits == 24)
    );

    bind_buffers(world, &[first], Some(TargetRef::Render(second)));
    record(world, clear_all());
    let next = run(world);
    assert_eq!(
        clears(&next),
        [Attachments::single(Some(whole(first)), Some(whole(second)))]
    );
    assert!(
        next.frame
            .render_textures
            .iter()
            .all(|spec| spec.id != retired)
    );
}

#[test]
fn a_target_of_several_colors_keeps_every_one_in_order_and_its_depth() {
    let mut world = world();
    let [a, b, c, depth] = four(&mut world);
    let colors = [a, b, c].map(TargetRef::Render);
    record(&mut world, target(&colors, Some(TargetRef::Render(depth))));
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    assert_eq!(
        clears(&adapted),
        [Attachments {
            colors: vec![whole(a), whole(b), whole(c)],
            depth: Some(whole(depth)),
        }]
    );
    assert!(
        !adapted
            .report
            .census
            .keys()
            .any(|reason| reason.contains("left out")),
        "nothing is counted as left out: {:?}",
        adapted.report.census
    );
}

#[test]
fn several_colors_without_a_depth_target_use_the_depth_of_the_first() {
    let mut world = world();
    let [a, b, ..] = four(&mut world);
    record(&mut world, target(&[a, b].map(TargetRef::Render), None));
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    assert_eq!(
        clears(&adapted),
        [Attachments {
            colors: vec![whole(a), whole(b)],
            depth: Some(whole(a)),
        }]
    );
}

#[test]
fn a_camera_set_up_with_buffers_draws_into_all_of_them_at_once() {
    let mut world = world();
    let [a, b, c, depth] = four(&mut world);
    let camera = camera(&mut world);
    let buffers = CameraBuffers::new(&[a, b, c], Some(depth)).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    record(&mut world, clear_all());
    // A pipeline binds the camera target by name, which stands for the buffers.
    record(&mut world, target(&[TargetRef::CameraTarget], None));
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    let expected = Attachments {
        colors: vec![whole(a), whole(b), whole(c)],
        depth: Some(whole(depth)),
    };
    assert_eq!(clears(&adapted), [expected.clone(), expected]);
    assert!(
        adapted.report.skipped.is_empty(),
        "{:?}",
        adapted.report.skipped
    );
}

#[test]
fn camera_buffers_without_a_depth_texture_use_the_depth_of_the_first_color() {
    let mut world = world();
    let [a, b, ..] = four(&mut world);
    let camera = camera(&mut world);
    let buffers = CameraBuffers::new(&[a, b], None).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    assert_eq!(
        clears(&adapted),
        [Attachments {
            colors: vec![whole(a), whole(b)],
            depth: Some(whole(a)),
        }]
    );
}

#[test]
fn a_later_setup_with_a_target_texture_replaces_the_buffers() {
    let mut world = world();
    let [a, b, c, _] = four(&mut world);
    let camera = camera(&mut world);
    let buffers = CameraBuffers::new(&[a, b], None).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    record(&mut world, setup(camera, TargetRef::Render(c), None));
    record(&mut world, clear_all());
    // The camera target now names the one texture.
    record(&mut world, target(&[TargetRef::CameraTarget], None));
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    let only = Attachments::single(Some(whole(c)), Some(whole(c)));
    assert_eq!(clears(&adapted), [only.clone(), only]);
}

#[test]
fn colors_that_a_pass_cannot_draw_into_together_are_skipped_by_name() {
    let mut world = world();
    let [a, b, ..] = four(&mut world);
    let small = render_texture(&mut world, [4, 4]);
    let camera = camera(&mut world);
    let eight = [(); 8].map(|()| render_texture(&mut world, [8, 8]));
    record(&mut world, target(&[a, a].map(TargetRef::Render), None));
    record(&mut world, target(&[a, small].map(TargetRef::Render), None));
    record(
        &mut world,
        target(&[TargetRef::None, TargetRef::Render(b)], None),
    );
    // The camera's eight buffers and one more are nine colors.
    let buffers = CameraBuffers::new(&eight, None).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    record(
        &mut world,
        target(&[TargetRef::CameraTarget, TargetRef::Render(a)], None),
    );
    let adapted = run(&mut world);
    for (skip, count) in [
        (Skip::RepeatedColorTarget, 1),
        (Skip::ColorSizeMismatch, 1),
        (Skip::EmptyColorSlot, 1),
        (Skip::TooManyColorTargets, 1),
    ] {
        assert_eq!(adapted.report.skipped.get(&skip), Some(&count), "{skip:?}");
    }
}

#[test]
fn buffers_that_cannot_be_drawn_into_together_leave_the_draws_with_no_target() {
    let mut world = world();
    let [a, ..] = four(&mut world);
    let small = render_texture(&mut world, [4, 4]);
    let camera = camera(&mut world);
    record(&mut world, target(&[TargetRef::Render(a)], None));
    let buffers = CameraBuffers::new(&[a, small], None).unwrap();
    record(
        &mut world,
        setup(camera, TargetRef::CameraTarget, Some(buffers)),
    );
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    assert!(clears(&adapted).is_empty(), "the clear has nowhere to go");
    assert_eq!(
        adapted.report.skipped.get(&Skip::ColorSizeMismatch),
        Some(&1)
    );
    assert_eq!(adapted.report.skipped.get(&Skip::UnboundTarget), Some(&1));
}

#[test]
fn a_depth_texture_of_another_size_is_counted_as_left_out() {
    let mut world = world();
    let [a, ..] = four(&mut world);
    let small = render_texture(&mut world, [4, 4]);
    record(
        &mut world,
        target(&[TargetRef::Render(a)], Some(TargetRef::Render(small))),
    );
    let adapted = run(&mut world);
    assert_eq!(
        adapted.report.census["depth target left out: its size differs from the color's"],
        1
    );
}

#[test]
fn a_clear_in_every_target_clears_all_the_colors_with_one_value() {
    let mut world = world();
    let [a, b, c, _] = four(&mut world);
    record(&mut world, target(&[a, b, c].map(TargetRef::Render), None));
    record(&mut world, clear_all());
    let adapted = run(&mut world);
    let [Record::Clear { clear, .. }] = adapted.frame.records.as_slice() else {
        panic!("one clear: {:?}", adapted.frame.records);
    };
    assert_eq!(
        *clear,
        Clear {
            color: Some([0.25, 0.5, 0.75, 1.0]),
            depth: Some(1.0),
            stencil: None,
        }
    );
}

fn buffer_pair(work: &OffscreenWork) -> [RenderTextureId; 3] {
    let OffscreenWork::SetRenderTarget {
        color,
        depth: Some(TargetRef::Render(depth)),
        mip: 0,
        face: -1,
        slice: 0,
    } = work
    else {
        panic!("expected a binding with separate depth at slice zero: {work:?}");
    };
    let [TargetRef::Render(first), TargetRef::Render(second)] = color.as_slice() else {
        panic!("expected two render textures: {color:?}");
    };
    [*first, *second, *depth]
}

#[test]
fn managed_setup_targets_keep_order_and_reject_unsupported_actions_atomically() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    host.run_slice(&root.join("csharp/PortableFixture/setup-targets.fixture"))
        .unwrap();
    let snapshot = host.graphics_snapshot().unwrap();
    host.unload_slice().unwrap();

    let [direct, setup, clear] = snapshot.work.as_slice() else {
        panic!("expected two bindings and one clear: {:?}", snapshot.work);
    };
    let [first, second, depth] = buffer_pair(direct);
    assert_ne!(first, second);
    assert_ne!(first, depth);
    assert_ne!(second, depth);
    assert_eq!(buffer_pair(setup), [second, first, depth]);
    assert_eq!(*clear, clear_all());

    let adapted = adapt(
        &snapshot,
        &available(&snapshot, 1, &[]),
        &Settings::default(),
    );
    let [Record::Clear { target, clear }] = adapted.frame.records.as_slice() else {
        panic!("expected one clear: {:?}", adapted.frame.records);
    };
    assert_eq!(target.colors, [whole(second), whole(first)]);
    assert_eq!(target.depth, Some(whole(depth)));
    assert_eq!(clear.color, Some([0.25, 0.5, 0.75, 1.0]));
    assert_eq!(clear.depth, Some(1.0));
    assert_eq!(clear.stencil, None);
    assert!(
        adapted.report.skipped.is_empty(),
        "{:?}",
        adapted.report.skipped
    );
}
