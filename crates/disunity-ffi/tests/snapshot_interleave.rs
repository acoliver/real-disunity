use std::ptr;

use worldrunner_disunity_ffi::{
    abi::{disunity_world_create, disunity_world_destroy},
    graphics::{
        DisunityRenderTexture, disunity_render_texture_create, disunity_render_texture_write,
    },
    graphics_offscreen::{DisunityOffscreenWork, disunity_offscreen_record},
    graphics_snapshot::{disunity_graphics_snapshot, take_graphics_snapshot},
};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, RenderTextureId, TargetRef, TextureRef,
    snapshot_wire::{COMPLETE_TAKE, DeltaEntry, DeltaFrame, SnapshotCache},
};

fn delta_len(world: u64, serial: u64) -> u32 {
    let mut length = 0;
    let result =
        unsafe { disunity_graphics_snapshot(world, serial, ptr::null_mut(), 0, &mut length) };
    assert_eq!(result.code, 0, "size query for serial {serial}");
    assert_ne!(length, 0);
    length
}

fn copy_delta(world: u64, serial: u64, length: u32) -> Vec<u8> {
    let mut bytes = vec![0; length as usize];
    let mut written = 0;
    let result = unsafe {
        disunity_graphics_snapshot(world, serial, bytes.as_mut_ptr(), length, &mut written)
    };
    assert_eq!(result.code, 0, "copy for serial {serial}");
    assert_eq!(written, length);
    bytes
}

fn read_delta(world: u64, serial: u64) -> Vec<u8> {
    copy_delta(world, serial, delta_len(world, serial))
}

fn record_blit(world: u64, target: u64, pass: i32) {
    let record = DisunityOffscreenWork {
        kind: 1,
        target,
        pass,
        ..Default::default()
    };
    assert_eq!(unsafe { disunity_offscreen_record(world, &record) }.code, 0);
}

fn assert_blit_take(snapshot: &GraphicsSnapshot, target: u64, width: u32, pass: i32) {
    let target = RenderTextureId::from_bits(target);
    assert_eq!(snapshot.render_textures[&target].width, width);
    assert_eq!(
        snapshot.work.as_slice(),
        &[OffscreenWork::Blit {
            source: TextureRef::None,
            target: TargetRef::Render(target),
            material: None,
            pass,
        }]
    );
}

fn new_target() -> (u64, u64, DisunityRenderTexture) {
    let (mut world, mut target) = (0, 0);
    assert_eq!(unsafe { disunity_world_create(&mut world) }.code, 0);
    let desc = texture_desc();
    assert_eq!(
        unsafe { disunity_render_texture_create(world, &desc, &mut target) }.code,
        0
    );
    (world, target, desc)
}

fn texture_desc() -> DisunityRenderTexture {
    DisunityRenderTexture {
        width: 8,
        height: 8,
        format: 8,
        mip_count: 1,
        filter: 1,
        aniso_level: 1,
        dimension: 2,
        volume_depth: 1,
        ..Default::default()
    }
}

#[test]
fn typed_take_preserves_pending_delta_and_complete_replay() {
    let (world, target, mut desc) = new_target();
    let mut cache = SnapshotCache::default();
    cache
        .apply_complete(&read_delta(world, COMPLETE_TAKE))
        .unwrap();

    record_blit(world, target, 1);
    let base = cache.serial();
    let length = delta_len(world, base);

    desc.width = 16;
    assert_eq!(
        unsafe { disunity_render_texture_write(world, target, &desc) }.code,
        0
    );
    record_blit(world, target, 2);
    let typed = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&typed, target, 16, 2);

    // Copy with the original serial and capacity, without another size query.
    let pending = copy_delta(world, base, length);
    assert_eq!(DeltaFrame::decode(&pending).unwrap().base_serial, base);
    let frozen = cache.apply(&pending).unwrap();
    let frozen_serial = cache.serial();
    assert_blit_take(&frozen, target, 8, 1);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());

    // The replay must leave newly queued work for the next real delta.
    record_blit(world, target, 3);
    let replay = cache
        .apply_complete(&read_delta(world, COMPLETE_TAKE))
        .unwrap();
    assert_eq!(cache.serial(), frozen_serial);
    assert_eq!(replay, frozen);

    let next = read_delta(world, frozen_serial);
    let frame = DeltaFrame::decode(&next).unwrap();
    assert_eq!(
        (frame.take_serial, frame.base_serial),
        (frozen_serial + 1, frozen_serial)
    );
    assert!(
        frame
            .entries
            .iter()
            .any(|entry| { matches!(entry, DeltaEntry::Full { tag, .. } if tag == b"RTEX") })
    );
    let edited = cache.apply(&next).unwrap();
    assert_blit_take(&edited, target, 16, 3);

    let idle = read_delta(world, cache.serial());
    assert!(cache.apply(&idle).unwrap().work.is_empty());
    assert_eq!(unsafe { disunity_world_destroy(world) }.code, 0);
}

fn retry_for_new_base(world: u64, serial: u64) -> Vec<u8> {
    // Changing the requested base can change the size. Retry without another query.
    let mut short = [0xa5];
    let mut needed = 0;
    let result =
        unsafe { disunity_graphics_snapshot(world, serial, short.as_mut_ptr(), 1, &mut needed) };
    assert_ne!(result.code, 0);
    assert_eq!(short, [0xa5]);
    assert!(needed > 1);
    copy_delta(world, serial, needed)
}

fn deliver_two() -> (u64, u64, u64, SnapshotCache) {
    let (world, target, mut texture) = new_target();
    let mut cache = SnapshotCache::default();
    cache.apply(&read_delta(world, COMPLETE_TAKE)).unwrap();
    let first = cache.serial();
    texture.width = 16;
    assert_eq!(
        unsafe { disunity_render_texture_write(world, target, &texture) }.code,
        0
    );
    // Keep the base and probe in work mode so the blit does not invalidate MATL.
    record_blit(world, target, 11);
    let second = read_delta(world, first);
    assert_eq!(DeltaFrame::decode(&second).unwrap().base_serial, first);
    assert_blit_take(&cache.apply(&second).unwrap(), target, 16, 11);
    assert!(0 < first && first < cache.serial() && cache.serial() < COMPLETE_TAKE);
    (world, target, first, cache)
}

#[test]
fn pending_copy_reencodes_the_frozen_take_for_a_newer_base() {
    let (control, control_target, control_stale, mut control_cache) = deliver_two();
    let control_newest = control_cache.serial();
    record_blit(control, control_target, 17);
    let expected = read_delta(control, control_stale);
    let expected_frame = DeltaFrame::decode(&expected).unwrap();
    assert_eq!(
        (expected_frame.take_serial, expected_frame.base_serial),
        (control_newest + 1, 0)
    );
    // The stale request sends MATL in full even though the newest base has its revision.
    let material_revision = control_cache.revision(*b"MATL").unwrap();
    assert!(expected_frame.entries.iter().any(|entry| matches!(entry,
        DeltaEntry::Full { tag, revision, .. } if tag == b"MATL" && *revision == material_revision
    )));
    let expected_snapshot = control_cache.apply_complete(&expected).unwrap();
    assert_blit_take(&expected_snapshot, control_target, 16, 17);
    assert_eq!(unsafe { disunity_world_destroy(control) }.code, 0);

    let (world, target, stale, mut cache) = deliver_two();
    let newest = cache.serial();
    assert_eq!(
        (target, stale, newest),
        (control_target, control_stale, control_newest)
    );
    assert_eq!(cache.revision(*b"MATL"), Some(material_revision));
    record_blit(world, target, 17);
    let length = delta_len(world, stale);
    assert_eq!(length as usize, expected.len());

    let later_texture = DisunityRenderTexture {
        width: 32,
        ..texture_desc()
    };
    assert_eq!(
        unsafe { disunity_render_texture_write(world, target, &later_texture) }.code,
        0
    );
    record_blit(world, target, 29);
    // The copy uses a newer delivered serial, an ordinary request distinct from COMPLETE_TAKE.
    let copied = retry_for_new_base(world, newest);
    let frozen = DeltaFrame::decode(&copied).unwrap();
    assert_eq!(
        (frozen.take_serial, frozen.base_serial),
        (newest + 1, newest)
    );
    assert!(frozen.entries.contains(&DeltaEntry::Same {
        tag: *b"MATL",
        revision: material_revision,
    }));
    assert!(copied.len() < length as usize);
    let frozen_snapshot = cache.apply(&copied).unwrap();
    assert_blit_take(&frozen_snapshot, target, 16, 17);
    assert_eq!(frozen_snapshot, expected_snapshot);

    let following = read_delta(world, cache.serial());
    let next = DeltaFrame::decode(&following).unwrap();
    assert_eq!(
        (next.take_serial, next.base_serial),
        (frozen.take_serial + 1, frozen.take_serial)
    );
    assert_blit_take(&cache.apply(&following).unwrap(), target, 32, 29);
    let idle = cache.apply(&read_delta(world, next.take_serial)).unwrap();
    assert_eq!(
        idle.render_textures[&RenderTextureId::from_bits(target)].width,
        32
    );
    assert!(idle.work.is_empty(), "the later blit is delivered once");
    assert_eq!(unsafe { disunity_world_destroy(world) }.code, 0);
}

#[test]
fn cleared_global_start_survives_typed_take_retry_and_replay() {
    use worldrunner_disunity_ffi::graphics_properties::{
        disunity_shader_float_write, disunity_shader_properties_clear,
    };
    use worldrunner_world_simulation::graphics::PropertyValue;

    let (world, target, _) = new_target();
    let set_gain = |value| {
        let write =
            unsafe { disunity_shader_float_write(world, 1, 0, b"_Gain".as_ptr(), 5, value) };
        assert_eq!(write.code, 0);
    };
    set_gain(3.0);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
    record_blit(world, target, 1);
    let mut cache = SnapshotCache::default();
    let primed = cache
        .apply_complete(&read_delta(world, COMPLETE_TAKE))
        .unwrap();
    let live = primed.global.as_ref().unwrap();
    assert_eq!(live.properties.float("_Gain"), Some(3.0));
    let base = cache.serial();

    // Clearing properties also clears the replay start without changing its generation.
    assert_eq!(disunity_shader_properties_clear(world, 1, 0).code, 0);
    set_gain(7.0);
    record_blit(world, target, 2);
    delta_len(world, base + 1);
    record_blit(world, target, 3);
    let typed = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&typed, target, 8, 3);
    assert_eq!(
        typed.global.as_ref().unwrap().properties.float("_Gain"),
        Some(7.0)
    );

    let frozen = cache.apply(&retry_for_new_base(world, base)).unwrap();
    assert_eq!(cache.serial(), base + 1);
    let start = frozen.global.as_ref().unwrap();
    assert_eq!(start.generation, live.generation);
    assert_eq!(
        start.properties.float("_Gain"),
        None,
        "cleared replay start"
    );
    assert_eq!(frozen.work.len(), 2);
    assert_eq!(
        frozen.work[0],
        OffscreenWork::SetGlobal(PropertyValue::Float("_Gain".into(), 7.0))
    );
    assert!(matches!(
        frozen.work[1],
        OffscreenWork::Blit { pass: 2, .. }
    ));
    let replay = cache
        .apply_complete(&read_delta(world, COMPLETE_TAKE))
        .unwrap();
    assert_eq!(cache.serial(), base + 1);
    assert_eq!(replay, frozen);
    assert_eq!(unsafe { disunity_world_destroy(world) }.code, 0);
}
