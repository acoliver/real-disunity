use std::{path::Path, sync::Arc};
use worldrunner_disunity_runtime::{DisunityHost, PresentationBase, PresentationExport};

const SIZE: [u32; 2] = [80, 40];
const FIRST_GLYPH: u64 = 8;

pub(super) fn assert_export_from_base(host: &mut DisunityHost, root: &Path) {
    let fixture = root.join("csharp/PortableFixture/lit-sprites.fixture");
    host.run_slice(&fixture).unwrap();
    let initial = full(host, None);
    assert_eq!(initial.plan().quads.len(), 3);

    let PresentationExport::Same(same) = host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, Some(&initial))
        .unwrap()
    else {
        panic!("the exact applied base remains current without intervening mutation");
    };
    assert!(Arc::ptr_eq(same.plan(), initial.plan()));

    let rejected = full(host, None);
    assert_eq!(rejected.plan(), initial.plan());
    let recovered = full(host, Some(&initial));
    assert_eq!(recovered.plan(), initial.plan());
    assert!(!Arc::ptr_eq(recovered.plan(), rejected.plan()));

    host.advance(1, 100).unwrap();
    let current = match host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, Some(&recovered))
        .unwrap()
    {
        PresentationExport::Changed(base) | PresentationExport::Full(base) => base,
        PresentationExport::Same(_) => panic!("advancing dirties the prepared base"),
    };
    assert_ne!(current.plan().quads, initial.plan().quads);
    assert_eq!(current.plan(), full(host, None).plan());
    host.unload_slice().unwrap();

    host.run_slice(&fixture).unwrap();
    let reloaded = full(host, Some(&current));
    assert_eq!(reloaded.plan(), initial.plan());
    host.advance(1, 100).unwrap();
    let legacy = host.export_presentation(SIZE, FIRST_GLYPH).unwrap();
    assert_eq!(full(host, Some(&reloaded)).plan().as_ref(), &legacy);
    host.unload_slice().unwrap();

    let idle_was_full = assert_managed_scheduler_reuses_idle_base(host, root);
    assert_managed_scheduler_observes_authored_change(host, root);
    assert!(
        !idle_was_full,
        "idle managed Update observed pointer input without changing presentation; expected Same, got Full"
    );
    assert_prepared_meshes_keep_base(host, root);
    assert_base_scope(host, &fixture);
    // Profiling stays enabled on this thread. Check the unprofiled case first.
    assert_prepare_profile(host, &fixture);
    assert_prepared_ui_keeps_base(host, root);
}

/// The split export and the native profile of a prepare: nothing is recorded until the update is
/// profiled, and then the record names how the prepare went and the feed rows behind it.
fn assert_prepare_profile(host: &mut DisunityHost, fixture: &Path) {
    host.run_slice(fixture).unwrap();
    let prepared = host
        .prepare_presentation_from_base(SIZE, FIRST_GLYPH, None)
        .unwrap();
    assert_eq!(host.presentation_prepare_profile().unwrap(), None);
    let PresentationExport::Full(initial) =
        host.read_prepared_presentation(prepared, None).unwrap()
    else {
        panic!("a prepare without a base is a full export");
    };

    host.profile_graphics_update(7).unwrap();
    host.advance(1, 100).unwrap();
    let prepared = host
        .prepare_presentation_from_base(SIZE, FIRST_GLYPH, Some(&initial))
        .unwrap();
    let fields = host
        .presentation_prepare_profile()
        .unwrap()
        .expect("a profiled prepare leaves a record")
        .to_string();
    let exported = host
        .read_prepared_presentation(prepared, Some(&initial))
        .unwrap();
    let PresentationExport::Changed(_) = exported else {
        panic!("advancing changes the frame the base describes: {exported:?}");
    };
    assert!(fields.starts_with("prepare_decision=changed "), "{fields}");
    let rows: u32 = fields
        .split_whitespace()
        .filter(|field| field.starts_with("feed_"))
        .map(|field| field.split_once('=').unwrap().1.parse::<u32>().unwrap())
        .sum();
    assert!(rows > 0, "the advance left feed rows behind: {fields}");
    host.unload_slice().unwrap();
}

fn assert_managed_scheduler_reuses_idle_base(host: &mut DisunityHost, root: &Path) -> bool {
    let fixture = root.join("csharp/PortableFixture/cadence-idle.fixture");
    host.run_slice(&fixture).unwrap();
    host.set_screen(80, 40).unwrap();
    let initial = full(host, None);
    host.push_pointer(
        host.input_time().unwrap() + std::time::Duration::from_nanos(1),
        worldrunner_world_simulation::PointerEvent::Moved([10.0, 10.0]),
    )
    .unwrap();
    host.advance(1, 60).unwrap();
    let result = host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, Some(&initial))
        .unwrap();
    let was_full = match result {
        PresentationExport::Same(idle) => {
            assert!(Arc::ptr_eq(idle.plan(), initial.plan()));
            false
        }
        PresentationExport::Full(_) => true,
        PresentationExport::Changed(_) => {
            panic!("idle managed Update unexpectedly changed presentation")
        }
    };
    println!(
        "managed idle case returned {}",
        if was_full { "Full" } else { "Same" }
    );
    host.unload_slice().unwrap();
    was_full
}

fn assert_managed_scheduler_observes_authored_change(host: &mut DisunityHost, root: &Path) {
    let fixture = root.join("csharp/PortableFixture/cadence-move.fixture");
    host.run_slice(&fixture).unwrap();
    host.set_screen(80, 40).unwrap();
    let initial = full(host, None);
    host.push_pointer(
        host.input_time().unwrap() + std::time::Duration::from_nanos(1),
        worldrunner_world_simulation::PointerEvent::Moved([10.0, 10.0]),
    )
    .unwrap();
    host.advance(1, 60).unwrap();
    host.push_pointer(
        host.input_time().unwrap() + std::time::Duration::from_nanos(1),
        worldrunner_world_simulation::PointerEvent::Button {
            button: worldrunner_world_simulation::PointerButton::Left,
            pressed: true,
        },
    )
    .unwrap();
    host.advance(1, 60).unwrap();
    let PresentationExport::Changed(changed) = host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, Some(&initial))
        .unwrap()
    else {
        panic!("the second managed input moves the fixture sprite and must produce Changed");
    };
    assert_ne!(changed.plan().quads, initial.plan().quads);
    println!("authored second-input control returned Changed with moved sprite geometry");
    host.unload_slice().unwrap();
}

fn assert_prepared_ui_keeps_base(host: &mut DisunityHost, root: &Path) {
    let size = [64, 64];
    host.run_slice(&root.join("csharp/PortableFixture/retained-ui.fixture"))
        .unwrap();
    host.profile_graphics_update(1).unwrap();
    let PresentationExport::Full(prepared) = host
        .export_presentation_from_base(size, FIRST_GLYPH, None)
        .unwrap()
    else {
        panic!("the first UI export needs a full frame");
    };

    // The front overlay, underlay and world-space canvas are separate roots.
    assert_ui_counts(host, [0, 3, 0]);
    let ui = host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 7);
    assert_eq!(ui.coverage.len(), 1);

    host.profile_graphics_update(2).unwrap();
    let PresentationExport::Same(same) = host
        .export_presentation_from_base(size, FIRST_GLYPH, Some(&prepared))
        .unwrap()
    else {
        panic!("reading prepared UI and glyph coverage keeps the applied base current");
    };
    assert!(Arc::ptr_eq(same.plan(), prepared.plan()));
    assert_ui_counts(host, [0; 3]);
    host.unload_slice().unwrap();
}

fn assert_ui_counts(host: &DisunityHost, expected: [u64; 3]) {
    let profile = host
        .presentation_prepare_profile()
        .unwrap()
        .unwrap()
        .to_string();
    for (key, count) in ["ui_leaf_patches", "ui_whole_refreshes", "ui_fallbacks"]
        .into_iter()
        .zip(expected)
    {
        let values: Vec<_> = profile
            .split_whitespace()
            .filter_map(|field| field.split_once('='))
            .filter_map(|(name, value)| (name == key).then_some(value))
            .collect();
        assert_eq!(values, [count.to_string()], "{key} in {profile}");
    }
}

fn assert_prepared_meshes_keep_base(host: &mut DisunityHost, root: &Path) {
    host.run_slice(&root.join("csharp/PortableFixture/mesh.fixture"))
        .unwrap();
    let prepared = full(host, None);
    let objects = host.mesh_objects().unwrap();
    assert_eq!(objects.len(), 1, "Full exposes the prepared mesh count");
    assert_eq!(objects[0].slots.len(), 2);

    let PresentationExport::Same(same) = host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, Some(&prepared))
        .unwrap()
    else {
        panic!("reading prepared mesh rows keeps the applied base current");
    };
    assert!(Arc::ptr_eq(same.plan(), prepared.plan()));

    let reused = host.mesh_objects().unwrap();
    assert_eq!(reused.len(), objects.len(), "Same preserves the mesh count");
    assert_eq!(reused[0].mesh, objects[0].mesh);
    host.unload_slice().unwrap();
}

fn assert_base_scope(host: &mut DisunityHost, fixture: &Path) {
    host.run_slice(fixture).unwrap();
    for (viewport, glyph_floor) in [([81, 40], FIRST_GLYPH), (SIZE, FIRST_GLYPH + 1)] {
        let original = full(host, None);
        let PresentationExport::Full(scoped) = host
            .export_presentation_from_base(viewport, glyph_floor, Some(&original))
            .unwrap()
        else {
            panic!("a viewport or glyph floor change needs a full export");
        };
        assert!(!Arc::ptr_eq(scoped.plan(), original.plan()));

        let PresentationExport::Same(same) = host
            .export_presentation_from_base(viewport, glyph_floor, Some(&scoped))
            .unwrap()
        else {
            panic!("the replacement token is reusable at its new scope");
        };
        assert!(Arc::ptr_eq(same.plan(), scoped.plan()));
    }
    host.unload_slice().unwrap();
}

fn full(host: &mut DisunityHost, base: Option<&PresentationBase>) -> PresentationBase {
    let PresentationExport::Full(prepared) = host
        .export_presentation_from_base(SIZE, FIRST_GLYPH, base)
        .unwrap()
    else {
        panic!("an absent, displaced, or wrong-world base needs a full export");
    };
    prepared
}

pub(super) fn assert_ui_samples_the_drawn_render_target(host: &mut DisunityHost, root: &Path) {
    use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};
    use worldrunner_world_simulation::ui::UiTexture;

    host.run_slice(&root.join("csharp/PortableFixture/ui-target-draw.fixture"))
        .unwrap();
    for _ in 0..2 {
        host.export_presentation([64, 64], 8).unwrap();
        let frame = host.graphics_snapshot().unwrap();
        let [
            OffscreenWork::SetRenderTarget { color, mip: 0, .. },
            OffscreenWork::ClearRenderTarget {
                color: true,
                depth: true,
                value,
                ..
            },
        ] = frame.work.as_slice()
        else {
            panic!("expected a target bind and clear: {:?}", frame.work);
        };
        let [TargetRef::Render(target)] = color.as_slice() else {
            panic!("expected one render texture: {color:?}");
        };
        assert_eq!(*value, [1., 1., 0., 1.]);
        let texture = &frame.render_textures[target];
        assert_eq!((texture.width, texture.height), (8, 8));
        let ui = host.ui_presentation().unwrap();
        assert_eq!(ui.draws.len(), 1);
        assert_eq!(ui.draws[0].texture, Some(UiTexture::Target(*target)));
        let mut corners = ui.draws[0]
            .corners
            .map(|[x, y, _]| [x.to_bits(), y.to_bits()]);
        corners.sort_unstable();
        assert_eq!(
            corners,
            [[16_f32, 16_f32], [16., 48.], [48., 16.], [48., 48.]]
                .map(|corner| corner.map(f32::to_bits))
        );
        assert!(host.graphics_snapshot().unwrap().work.is_empty());
        host.advance(1, 100).unwrap();
    }
    assert!(host.graphics_snapshot().unwrap().work.is_empty());
    host.unload_slice().unwrap();
}
