use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, PropertyValue, RenderTextureId, TargetRef, TextureRef,
};

use crate::offscreen::frame::{Adapted, Available, Settings, adapt_snapshot};
use crate::offscreen::{FrameWork, UiBatch, UiProgress, ids};

use super::super::snapshot;
use super::{
    ARGB32, clear, draw_list, filled, new_camera, set_global_in_earlier_take, target, texture_slot,
    world, write_last,
};

#[test]
fn later_prefix_cannot_alias_a_frozen_ui_texture() {
    let mut world = world();
    let source = filled(&mut world, [1., 0., 0., 1.]);
    let camera = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(source));
    draw_list(&mut world, camera, 1);
    let first = snapshot(&mut world);

    let adapt_prefix = |snapshot: &GraphicsSnapshot, progress: &mut UiProgress| {
        adapt_snapshot(
            FrameWork {
                snapshot,
                ui: None,
                batch: UiBatch::Prefix(progress),
            },
            &Available::default(),
            &Settings::default(),
            false,
            None,
        )
    };
    let mut committed = UiProgress::default();
    let prefix = adapt_prefix(&first, &mut committed);
    let s0 = frozen_copy(&prefix, ids::render_texture(source));
    assert_eq!(committed.textures().collect::<Vec<_>>(), [s0]);

    // The replacement covers the first list, but only its candidate progress may drop that copy.
    clear(&mut world, TargetRef::Render(source), [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Render(source));
    draw_list(&mut world, camera, 2);
    let mut later = snapshot(&mut world);

    // Model slot 0 at generation 2^27 without cycling the world allocator.
    let high = RenderTextureId::from_bits((1_u64 << 27) << 32);
    let textures = later.render_textures.make_mut();
    let desc = textures.remove(&source).unwrap();
    textures.insert(high, desc);
    let [
        OffscreenWork::SetRenderTarget { color, .. },
        OffscreenWork::ClearRenderTarget { .. },
        OffscreenWork::SetGlobal(PropertyValue::Texture(_, slot)),
        ..,
    ] = later.work.make_mut().as_mut_slice()
    else {
        panic!("expected a clear followed by a texture global write");
    };
    color[0] = TargetRef::Render(high);
    slot.texture = TextureRef::Render(high);

    let mut candidate = committed.clone();
    let adapted = adapt_prefix(&later, &mut candidate);
    let mut retry = committed.clone();
    assert_eq!(adapt_prefix(&later, &mut retry).frame, adapted.frame);
    assert_eq!(committed.textures().collect::<Vec<_>>(), [s0]);
    let records = &adapted.frame.records;
    assert!(
        records.iter().all(|record| record.target() != Some(s0)),
        "replacement authored a write to the retained UI copy {s0:?}"
    );
    assert!(
        adapted
            .frame
            .render_textures
            .iter()
            .all(|spec| spec.id != s0),
        "later prefix authored a texture spec for the retained UI copy {s0:?}"
    );
    let high_target = ids::render_texture(high);
    let s1 = frozen_copy(&adapted, high_target);
    assert_ne!(s1, s0);
    assert!(records.iter().any(|record| {
        matches!(record, Record::Clear { .. }) && record.target() == Some(high_target)
    }));
    assert_eq!(candidate.textures().collect::<Vec<_>>(), [s1]);
    assert_eq!(retry.textures().collect::<Vec<_>>(), [s1]);
}

#[test]
fn frozen_ui_globals_do_not_keep_the_live_revision() {
    let mut world = world();
    let source = target(&mut world, ARGB32);
    // An earlier take sets the texture, so the live state is the one the frame starts with.
    set_global_in_earlier_take(
        &mut world,
        PropertyValue::Texture("_Last".into(), texture_slot(TextureRef::Render(source))),
    );
    clear(&mut world, TargetRef::Render(source), [1., 0., 0., 1.]);
    let camera = new_camera(&mut world);
    draw_list(&mut world, camera, 1);
    let snapshot = snapshot(&mut world);
    let mut progress = UiProgress::default();
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: None,
            batch: UiBatch::Prefix(&mut progress),
        },
        &Available::default(),
        &Settings::default(),
        false,
        None,
    );
    let copy = frozen_copy(&adapted, ids::render_texture(source));
    assert_eq!(progress.textures().collect::<Vec<_>>(), [copy]);
    let live = adapted.frame.globals.revision;
    let frozen: Vec<_> = progress.global_revisions().collect();
    assert_ne!(live, 0);
    assert_eq!(frozen.len(), 1);
    assert_ne!(frozen[0], 0);
    assert_ne!(frozen[0], live, "the copy names other textures");
}

fn frozen_copy(adapted: &Adapted, expected_source: TextureId) -> TextureId {
    let mut copies = adapted.frame.records.iter().filter_map(|record| {
        if let Record::CopyTexture { source, target, .. } = *record {
            Some((source, target))
        } else {
            None
        }
    });
    let (source, target) = copies.next().expect("one frozen UI copy");
    assert_eq!(source, expected_source);
    assert!(copies.next().is_none());
    assert!(
        adapted
            .frame
            .render_textures
            .iter()
            .any(|spec| spec.id == target)
    );
    target
}
