//! The `play` executable is the one engine image: managed code binds to the executable's own
//! `disunity_*` exports, the Rust side calls the same functions directly, and one store holds the
//! worlds. No engine shared library is mapped.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use worldrunner_disunity_ffi::gpu_flush::disunity_gpu_flush;
use worldrunner_disunity_ffi::graphics::disunity_render_texture_destroy;
use worldrunner_disunity_ffi::scheduling::{disunity_world_time_write, time_setting};
use worldrunner_disunity_ffi::with_native_world;
use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, RendererMesh, TargetRef, TextureRef,
};
use worldrunner_world_simulation::{ComponentDesc, ComponentHandle, PointerEvent, PointerWheel};

use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};

fn surface_names() -> Vec<String> {
    let surface = Path::new(env!("CARGO_MANIFEST_DIR")).join("../disunity-ffi/abi/surface.g.txt");
    let text = std::fs::read_to_string(surface).expect("read the ABI surface");
    text.lines()
        .filter_map(|line| line.strip_prefix("fn "))
        .map(|line| line.split('(').next().expect("function name").to_owned())
        .collect()
}

/// The lookup is the managed side's own, `NativeLibrary.TryGetExport` on the main program, so the
/// same test checks the ELF dynamic symbols, the Mach-O exports and the PE export table.
#[test]
fn the_test_executable_exports_the_whole_abi_surface() {
    let _turn = fixture_turn();
    let host = booted_fixture_host();
    let names = surface_names();
    assert!(names.len() > 100, "the surface lists the ABI functions");
    let mut missing = Vec::new();
    for name in &names {
        match host.main_program_exports(name) {
            Ok(true) => {}
            Ok(false) => missing.push(name),
            Err(error) => panic!("looking up {name}: {error}"),
        }
    }
    assert!(
        missing.is_empty(),
        "the executable does not export {} of {} ABI functions: {:?}",
        missing.len(),
        names.len(),
        missing.iter().take(10).collect::<Vec<_>>()
    );
}

#[test]
fn a_name_the_executable_does_not_export_is_reported_missing() {
    let _turn = fixture_turn();
    let host = booted_fixture_host();
    assert!(matches!(
        host.main_program_exports("disunity_no_such_function"),
        Ok(false)
    ));
}

/// One store, one image: the world managed code created through the executable's exports is the
/// world in the Rust side's own store, and writes through the direct Rust calls reach managed code.
#[test]
fn managed_code_binds_to_the_main_program_with_one_store() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    host.run_slice(&root.join("csharp/PortableFixture/triangle.fixture"))
        .unwrap();

    let objects = host.export_objects().expect("the triangle objects");
    assert_eq!(objects.len(), 3);
    let (live, _) = worldrunner_disunity_ffi::store_statistics();
    assert_eq!(live, 1, "the Rust side's store holds the managed world");
    assert_eq!(host.store_statistics().0, live as u64);

    let world = host.world_handle().expect("a world handle");
    worldrunner_disunity_ffi::with_native_world(world, |_| ())
        .expect("the managed world is live in this image's store");

    // A write through the Rust side's ABI call is what managed code reads.
    let object = objects[0].object;
    let position = [7.0, 8.0, 9.0];
    host.set_position(object, position).unwrap();
    let observed = host.managed_position(object).unwrap();
    assert_eq!(observed.map(f32::to_bits), position.map(f32::to_bits));

    #[cfg(target_os = "linux")]
    {
        let maps = std::fs::read_to_string("/proc/self/maps").expect("read /proc/self/maps");
        let mapped: Vec<&str> = maps
            .lines()
            .filter(|line| line.contains("worldrunner_disunity_ffi"))
            .collect();
        assert!(mapped.is_empty(), "an engine library is mapped: {mapped:?}");
    }

    // Managed code destroys the world; the Rust side's store sees the handle go stale.
    host.unload_slice().unwrap();
    assert_eq!(worldrunner_disunity_ffi::store_statistics().0, 0);
    assert!(worldrunner_disunity_ffi::with_native_world(world, |_| ()).is_err());
}

fn next_take_host() -> DisunityHost {
    let mut host = booted_fixture_host();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    host.run_slice(&root.join("csharp/PortableFixture/next-take.fixture"))
        .unwrap();
    host
}

#[test]
fn managed_edits_reach_the_next_typed_take_after_an_abandoned_frame() {
    let _turn = fixture_turn();
    let mut host = next_take_host();

    let (abandoned, renderer, material) = take_wheel_frame(&mut host, [2., 0.25], 16);
    // Skip rendering this frame and keep its snapshot alive across the next managed edit.
    let (next, next_renderer, next_material) = take_wheel_frame(&mut host, [-3., 0.75], 32);

    assert_eq!(next_renderer, renderer, "the same live renderer was edited");
    assert_eq!(next_material, material, "the same live material was edited");
    assert_eq!(next.work[0], abandoned.work[0], "same camera and target");
    assert_ne!(next.work[1], abandoned.work[1], "fresh blit destination");
    assert_eq!(next.renderers[0].mesh, abandoned.renderers[0].mesh);
    assert_eq!(
        next.materials[&material].shader,
        abandoned.materials[&material].shader
    );
    assert_eq!(abandoned.renderers[0].local_to_world[12..15], [2., 0., 4.]);
    assert_eq!(
        abandoned.materials[&material]
            .properties
            .float("_NextTakeValue"),
        Some(0.25)
    );

    let empty = host.graphics_snapshot().unwrap();
    assert!(empty.work.is_empty(), "the next frame was also drained");
    assert!(empty.record_sets.is_empty());
    assert!(empty.renderers.is_empty());
    assert!(empty.materials.is_empty());

    // Publish an input cutoff at each scale before submitting the next wheel event.
    let world = host.world_handle().unwrap();
    assert_eq!(
        disunity_world_time_write(world, time_setting::TIME_SCALE, 0, 1).code,
        0,
        "pause the managed host"
    );
    host.advance(1, 10).unwrap();
    take_wheel_frame(&mut host, [5., 1.25], 16);

    assert_eq!(
        disunity_world_time_write(world, time_setting::TIME_SCALE, 1, 2).code,
        0,
        "set the managed host to half speed"
    );
    host.advance(1, 10).unwrap();
    take_wheel_frame(&mut host, [-6., 2.5], 32);

    host.unload_slice().unwrap();
}

#[test]
fn typed_frames_share_environment_until_a_managed_edit() {
    let _turn = fixture_turn();
    let mut host = next_take_host();
    let (first, _, _) = take_wheel_frame(&mut host, [2., 0.25], 16);
    let (same, _, _) = take_wheel_frame(&mut host, [-3., 0.75], 32);
    let (edited, _, _) = take_wheel_frame(&mut host, [4., 1.5], 16);
    let (after_edit, _, _) = take_wheel_frame(&mut host, [-3., 0.25], 32);
    assert!(host.graphics_snapshot().unwrap().work.is_empty());
    host.unload_slice().unwrap();

    assert_eq!(
        first.environment.ambient.unwrap().intensity.to_bits(),
        0.5_f32.to_bits()
    );
    assert_eq!(
        edited.environment.ambient.unwrap().intensity.to_bits(),
        1.5_f32.to_bits()
    );
    assert_eq!(first.environment, same.environment);
    assert_eq!(first.environment.reflection, edited.environment.reflection);
    assert!(
        !first.environment.ptr_eq(&edited.environment),
        "the edit must split the storage"
    );
    assert!(
        first.environment.ptr_eq(&same.environment),
        "unchanged typed frames must share environment storage"
    );
    assert!(
        edited.environment.ptr_eq(&after_edit.environment),
        "the edited environment becomes the retained section"
    );
}

#[test]
fn typed_flushes_share_environment_and_invalidate_a_destroyed_reflection() {
    let _turn = fixture_turn();
    let mut host = next_take_host();
    let observations = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&observations);
    host.set_gpu_flush(Box::new(move |flush| {
        recorded
            .borrow_mut()
            .push(flush.snapshot().map_err(|error| error.to_string())?);
        Ok(())
    }))
    .unwrap();

    let (frame, _, _) = take_wheel_frame(&mut host, [2., 0.25], 16);
    let first = take_wheel_flush(&mut host, &observations, [-3., 0.75]);
    let same = take_wheel_flush(&mut host, &observations, [2., 0.25]);
    assert_ne!(
        first.work[1], same.work[1],
        "each update blits to its own destination"
    );

    let custom = &first.environment.reflection.as_ref().unwrap().custom;
    let TextureRef::Render(reflection) = custom else {
        panic!("the fixture must name a render texture as its custom reflection: {custom:?}");
    };
    let world = host.world_handle().unwrap();
    assert_eq!(
        disunity_render_texture_destroy(world, reflection.to_bits()).code,
        0
    );
    assert_destroyed_reflection(world, custom, *reflection);

    let destroyed = take_wheel_flush(&mut host, &observations, [-3., 0.25]);
    let (next, _, _) = take_wheel_frame(&mut host, [2., 0.75], 16);
    assert!(host.graphics_snapshot().unwrap().work.is_empty());
    host.unload_slice().unwrap();

    assert_reflection_environment(&destroyed, &frame, &same, &first, &next, *reflection);
}

fn assert_destroyed_reflection(
    world: u64,
    custom: &TextureRef,
    reflection: worldrunner_world_simulation::graphics::RenderTextureId,
) {
    with_native_world(world, |world| {
        assert_eq!(
            &world.environment().reflection.as_ref().unwrap().custom,
            custom
        );
        assert!(world.render_texture(reflection).is_err());
    })
    .unwrap();
}

fn assert_reflection_environment(
    destroyed: &GraphicsSnapshot,
    frame: &GraphicsSnapshot,
    same: &GraphicsSnapshot,
    first: &GraphicsSnapshot,
    next: &GraphicsSnapshot,
    reflection: worldrunner_world_simulation::graphics::RenderTextureId,
) {
    assert_eq!(
        destroyed.environment.reflection.as_ref().unwrap().custom,
        TextureRef::Unsent
    );
    assert_eq!(
        frame.environment.reflection.as_ref().unwrap().custom,
        TextureRef::Render(reflection)
    );
    assert_eq!(
        same.environment.reflection.as_ref().unwrap().custom,
        TextureRef::Render(reflection)
    );
    assert_eq!(destroyed.environment.ambient, first.environment.ambient);
    assert!(
        !same.environment.ptr_eq(&destroyed.environment),
        "destroying a reflection texture must split the storage"
    );
    assert!(
        first.environment.ptr_eq(&same.environment),
        "unchanged synchronous flushes must share environment storage"
    );
    assert!(
        frame.environment.ptr_eq(&first.environment),
        "the frame and flush use the same retained section"
    );
    assert!(
        destroyed.environment.ptr_eq(&next.environment),
        "the next frame reuses the invalidated section"
    );
}

#[test]
fn failed_flush_drains_the_pair_before_an_empty_retry_and_fresh_input() {
    let _turn = fixture_turn();
    let mut host = next_take_host();
    let observations = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&observations);
    let mut fail_first = true;
    host.set_gpu_flush(Box::new(move |flush| {
        let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
        recorded.borrow_mut().push(snapshot);
        if std::mem::take(&mut fail_first) {
            return Err("synthetic refusal after the take".into());
        }
        Ok(())
    }))
    .unwrap();

    advance_wheel(&mut host, [2., 0.25]);
    let world = host.world_handle().unwrap();
    let pending = with_native_world(world, |world| world.offscreen_work().to_vec()).unwrap();
    assert_ne!(disunity_gpu_flush(world).code, 0);
    assert_eq!(observations.borrow().len(), 1);
    let failed = observations.borrow_mut().pop().unwrap();
    assert_eq!(failed.work.as_slice(), pending);
    assert_eq!(failed.record_renderers(0), Some([0].as_slice()));

    // The refused pair was drained, so the retry has nothing pending and skips the flush
    // callback; a replayed pair would reach it. A later take would hide any replayed work.
    assert_eq!(disunity_gpu_flush(world).code, 0);
    assert!(
        observations.borrow().is_empty(),
        "the retry replayed the refused pair"
    );
    let drained = host.graphics_snapshot().unwrap();
    assert!(drained.work.is_empty() && drained.record_sets.is_empty());

    let fresh = take_wheel_flush(&mut host, &observations, [-3., 0.75]);
    let destination = |snapshot: &GraphicsSnapshot| match snapshot.work.as_slice() {
        [
            OffscreenWork::CameraRender { .. },
            OffscreenWork::Blit {
                target: TargetRef::Render(id),
                ..
            },
        ] => *id,
        work => panic!("expected a camera and a blit to a render texture: {work:?}"),
    };
    assert_ne!(destination(&failed), destination(&fresh));
    assert_eq!(fresh.record_renderers(0), Some([0].as_slice()));
    host.unload_slice().unwrap();
}

fn take_wheel_flush(
    host: &mut DisunityHost,
    observations: &RefCell<Vec<GraphicsSnapshot>>,
    wheel: [f32; 2],
) -> GraphicsSnapshot {
    advance_wheel(host, wheel);
    let world = host.world_handle().unwrap();
    let pending = with_native_world(world, |world| world.offscreen_work().to_vec()).unwrap();
    assert!(matches!(
        pending.as_slice(),
        [
            OffscreenWork::CameraRender { .. },
            OffscreenWork::Blit { .. }
        ]
    ));
    assert_eq!(disunity_gpu_flush(world).code, 0);
    let mut snapshots = observations.borrow_mut();
    assert_eq!(snapshots.len(), 1, "one snapshot per synchronous flush");
    let snapshot = snapshots.pop().unwrap();
    assert_eq!(
        snapshot.work.as_slice(),
        pending,
        "the flush takes only this update's work"
    );
    let drained = host.graphics_snapshot().unwrap();
    assert!(drained.work.is_empty() && drained.record_sets.is_empty());
    snapshot
}

fn advance_wheel(host: &mut DisunityHost, [x, value]: [f32; 2]) {
    let at = host.input_time().unwrap() + Duration::from_nanos(1);
    host.push_pointer(
        at,
        PointerEvent::Wheel(PointerWheel::Lines([f64::from(x), f64::from(value)])),
    )
    .unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
}

fn check_wheel_world(
    host: &mut DisunityHost,
    position: [f32; 3],
    value: f32,
    blit_width: u32,
) -> (ComponentHandle, MaterialId, Vec<OffscreenWork>) {
    with_native_world(host.world_handle().unwrap(), |world| {
        let (renderer, mesh) = world
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::MeshRenderer(mesh) => Some((component, mesh)),
                _ => None,
            })
            .expect("the fixture registered a mesh renderer");
        let material = mesh.slot_materials[0].expect("the renderer has a material");
        let matrix = world.world_matrix(renderer.object).unwrap().to_cols_array();
        assert_eq!(matrix[12..15], position, "managed transform write");
        assert_eq!(
            world
                .material(material)
                .unwrap()
                .properties
                .float("_NextTakeValue"),
            Some(value),
            "managed material write"
        );
        let pending = world.offscreen_work();
        let [
            OffscreenWork::CameraRender { target, .. },
            OffscreenWork::Blit {
                source: TextureRef::Render(source),
                target: TargetRef::Render(destination),
                material: None,
                pass: -1,
            },
        ] = pending
        else {
            panic!("managed update must record exactly a camera render and blit: {pending:?}");
        };
        assert_eq!(target, source);
        assert_eq!(
            world.render_texture(*destination).unwrap().width,
            blit_width
        );
        (renderer.handle, material, pending.to_vec())
    })
    .unwrap()
}

fn check_wheel_snapshot(
    host: &mut DisunityHost,
    pending: &[OffscreenWork],
    material: MaterialId,
    position: [f32; 3],
    value: f32,
) -> GraphicsSnapshot {
    let snapshot = host.graphics_snapshot().unwrap();
    assert_eq!(
        snapshot.work.as_slice(),
        pending,
        "only this update's records"
    );
    assert_eq!(snapshot.record_renderers(0), Some([0].as_slice()));
    assert_eq!(snapshot.record_renderers(1), None);
    let [view] = snapshot.renderers.as_slice() else {
        panic!(
            "the camera must draw exactly the fixture mesh: {:?}",
            snapshot.renderers
        );
    };
    assert!(matches!(view.mesh, RendererMesh::Asset(_)));
    assert_eq!(view.materials, [Some(material)]);
    assert_eq!(
        view.local_to_world[12..15],
        position,
        "typed renderer placement"
    );
    assert_eq!(
        snapshot.materials[&material]
            .properties
            .float("_NextTakeValue"),
        Some(value),
        "typed material contents"
    );
    snapshot
}

fn take_wheel_frame(
    host: &mut DisunityHost,
    [x, value]: [f32; 2],
    blit_width: u32,
) -> (GraphicsSnapshot, ComponentHandle, MaterialId) {
    advance_wheel(host, [x, value]);

    // Check the managed producers at the world boundary before testing retained extraction.
    let position = [x, 0., 4.];
    let (renderer, material, pending) = check_wheel_world(host, position, value, blit_width);

    let snapshot = check_wheel_snapshot(host, &pending, material, position, value);
    (snapshot, renderer, material)
}
