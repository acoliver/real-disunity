//! Check the managed command boundary before viewer translation can combine or expand records.

use std::{cell::RefCell, rc::Rc};

use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, PropertyValue, RendererListDesc, TargetRef, TextureRef,
};

use super::fixture;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};

#[test]
fn managed_camera_flush_splits_each_advance_once() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path(), "portable-camera-canvas-flush-v1");
    let mut host = booted_fixture_host();
    let pending = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&pending);
    host.set_gpu_flush(Box::new(move |flush| {
        let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
        log.borrow_mut().push(snapshot);
        Ok(())
    }))
    .unwrap();
    host.run_slice(&request).unwrap();
    assert!(pending.borrow().is_empty(), "flush during fixture load");

    // On the second advance A repeats its cull and resets the grab before the canvas list.
    for reset in [false, true] {
        host.advance(16_000_000, 1_000_000_000).unwrap();
        let callbacks = pending.take();
        let [prefix] = callbacks.as_slice() else {
            panic!("expected one flush, got {}", callbacks.len());
        };
        let suffix = host.graphics_snapshot().unwrap();
        assert_split(prefix, &suffix, reset);
        assert!(host.graphics_snapshot().unwrap().work.is_empty());
    }
    host.unload_slice().unwrap();
}

fn assert_split(prefix: &GraphicsSnapshot, suffix: &GraphicsSnapshot, reset: bool) {
    use OffscreenWork::{Cull, DisableScissor, DrawMesh, EnableScissor, SetGlobal};
    let [screen, clear, first @ ..] = prefix.work.as_slice() else {
        panic!("missing screen initialization");
    };
    assert_screen(screen);
    assert_clear(clear);
    let first = if reset {
        let [
            Cull {
                culling_mask: 256,
                camera,
                ..
            },
            camera_work @ ..,
        ] = first
        else {
            panic!("missing repeated cull for A");
        };
        assert!(matches!(camera_work.first(), Some(Cull { camera: id, .. }) if camera == id));
        camera_work
    } else {
        first
    };
    let [
        resume,
        EnableScissor { rect },
        black,
        mesh,
        DisableScissor,
        second @ ..,
        last_black,
        last_mesh,
        DisableScissor,
    ] = suffix.work.as_slice()
    else {
        panic!("unexpected camera suffix: {:?}", suffix.work);
    };
    assert_screen(resume);
    assert_values(rect, [4., 4., 8., 8.]);
    let SetGlobal(PropertyValue::Texture(name, slot)) = black else {
        panic!("missing grab reset after flush");
    };
    assert_eq!(name, "_CanvasGrab");
    assert!(matches!(slot.texture, TextureRef::Asset(_)));
    assert!(matches!(
        mesh,
        DrawMesh {
            submesh: 0,
            pass: 0,
            instances: 1,
            ..
        }
    ));
    assert_eq!(last_black, black);
    assert_eq!(last_mesh, mesh);
    assert_camera(prefix, first, 256, mesh, reset.then_some(black));
    assert_camera(suffix, second, 512, mesh, None);
}

fn assert_camera(
    snapshot: &GraphicsSnapshot,
    work: &[OffscreenWork],
    mask: u32,
    mesh: &OffscreenWork,
    reset: Option<&OffscreenWork>,
) {
    use OffscreenWork::{
        CreateRendererList, Cull, DrawRendererList, EnableScissor, SetRenderTarget,
    };
    let [
        Cull {
            id: cull,
            culling_mask,
            ..
        },
        CreateRendererList {
            id: opaque,
            desc: opaque_desc,
        },
        CreateRendererList {
            id: scene,
            desc: scene_desc,
        },
        CreateRendererList {
            id: canvas,
            desc: canvas_desc,
        },
        SetRenderTarget { color, .. },
        clear,
        DrawRendererList { list: opaque_draw },
        grab @ ..,
        EnableScissor { rect },
        DrawRendererList { list: canvas_draw },
    ] = work
    else {
        panic!("unexpected camera commands for mask {mask}: {work:?}");
    };
    assert_eq!(*culling_mask, mask);
    assert_eq!(opaque_draw, opaque);
    assert_eq!(canvas_draw, canvas);
    assert_lists(*cull, opaque_desc, scene_desc, canvas_desc);
    assert_clear(clear);
    let [TargetRef::Render(target)] = color.as_slice() else {
        panic!("expected one camera target");
    };
    let (x, size) = if mask == 256 { (4., 8) } else { (20., 12) };
    let desc = &snapshot.render_textures[target];
    assert_eq!([desc.width, desc.height], [size; 2]);
    assert_values(rect, [x, 4., 8., 8.]);
    assert_camera_grab(snapshot, grab, reset, *target, mesh, mask);
}

fn assert_camera_grab(
    snapshot: &GraphicsSnapshot,
    grab: &[OffscreenWork],
    reset: Option<&OffscreenWork>,
    target: u64,
    mesh: &OffscreenWork,
    mask: u32,
) {
    let (x, size) = if mask == 256 { (4., 8) } else { (20., 12) };
    if let Some(black) = reset {
        let [binding, screen] = grab else {
            panic!("A must reset without a scene draw or grab: {grab:?}");
        };
        assert_eq!(binding, black);
        assert_screen(screen);
    } else {
        use OffscreenWork::{Blit, SetGlobal};
        let [
            DrawRendererList { list },
            Blit {
                source,
                target: TargetRef::Render(grab_target),
                material: None,
                pass: -1,
            },
            SetGlobal(PropertyValue::Texture(name, slot)),
            screen,
            EnableScissor { rect: probe },
            draw,
        ] = grab
        else {
            panic!("expected scene draw, grab, binding and probe: {grab:?}");
        };
        assert_eq!(list, scene);
        assert_eq!(*source, TextureRef::Render(target));
        assert_ne!(*grab_target, target);
        let desc = &snapshot.render_textures[grab_target];
        assert_eq!([desc.width, desc.height], [size; 2]);
        assert_eq!(name, "_CanvasGrab");
        assert_eq!(slot.texture, TextureRef::Render(*grab_target));
        assert_screen(screen);
        assert_values(probe, [x, 0., 8., 4.]);
        assert_eq!(draw, mesh);
    }
}

fn assert_lists(
    cull: u64,
    opaque_desc: &RendererListDesc,
    scene_desc: &RendererListDesc,
    canvas_desc: &RendererListDesc,
) {
    for (desc, tag, admits_marker) in [
        (opaque_desc, "Alpha", false),
        (scene_desc, "Alpha", true),
        (canvas_desc, "Empty", true),
    ] {
        let RendererListDesc::Draw {
            cull: parent,
            pass_tags,
            queue_min,
            queue_max,
            ..
        } = desc
        else {
            panic!("expected an ordinary renderer list: {desc:?}");
        };
        assert_eq!(*parent, cull);
        assert_eq!(pass_tags.as_slice(), [tag]);
        assert_eq!((*queue_min..=*queue_max).contains(&3000), admits_marker);
    }
}

fn assert_screen(work: &OffscreenWork) {
    assert!(
        matches!(work, OffscreenWork::SetRenderTarget { color, .. } if color.as_slice() == [TargetRef::CameraTarget])
    );
}

fn assert_clear(work: &OffscreenWork) {
    let OffscreenWork::ClearRenderTarget {
        value, color: true, ..
    } = work
    else {
        panic!("expected a color clear: {work:?}");
    };
    assert_values(value, [1., 0., 1., 1.]);
}

// The fixture passes these constants directly, without floating-point arithmetic.
fn assert_values(actual: &[f32; 4], expected: [f32; 4]) {
    assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
}
