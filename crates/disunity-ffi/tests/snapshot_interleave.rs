//! Each typed take retains its frame state across later writes and takes.
use worldrunner_disunity_ffi::{
    abi::{disunity_world_create, disunity_world_destroy},
    graphics::{
        DisunityRenderTexture, disunity_render_texture_create, disunity_render_texture_write,
    },
    graphics_offscreen::{DisunityOffscreenWork, disunity_offscreen_record},
    graphics_snapshot::take_graphics_snapshot,
};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, RenderTextureId, TargetRef, TextureRef,
};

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
fn held_takes_keep_their_textures_and_work_across_later_writes() {
    let (world, target, mut desc) = new_target();
    record_blit(world, target, 1);
    let first = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&first, target, 8, 1);

    desc.width = 16;
    assert_eq!(
        unsafe { disunity_render_texture_write(world, target, &desc) }.code,
        0
    );
    record_blit(world, target, 2);
    let second = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&second, target, 16, 2);

    desc.width = 32;
    assert_eq!(
        unsafe { disunity_render_texture_write(world, target, &desc) }.code,
        0
    );
    record_blit(world, target, 3);
    let third = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&third, target, 32, 3);
    assert_blit_take(&first, target, 8, 1);
    assert_blit_take(&second, target, 16, 2);

    let idle = take_graphics_snapshot(world).unwrap();
    assert_eq!(
        idle.render_textures[&RenderTextureId::from_bits(target)].width,
        32
    );
    assert!(idle.work.is_empty(), "each blit is drained once");
    assert_eq!(unsafe { disunity_world_destroy(world) }.code, 0);
}

#[test]
fn cleared_global_start_is_captured_before_later_work() {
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
    let primed = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&primed, target, 8, 1);
    let live = primed.global.as_ref().unwrap();
    assert_eq!(live.properties.float("_Gain"), Some(3.0));

    // Clearing properties also clears the replay start without changing its generation.
    assert_eq!(disunity_shader_properties_clear(world, 1, 0).code, 0);
    set_gain(7.0);
    record_blit(world, target, 2);
    let cleared = take_graphics_snapshot(world).unwrap();
    let start = cleared.global.as_ref().unwrap();
    assert_eq!(start.generation, live.generation);
    assert_eq!(
        start.properties.float("_Gain"),
        None,
        "cleared replay start"
    );
    assert_eq!(cleared.work.len(), 2);
    assert_eq!(
        cleared.work[0],
        OffscreenWork::SetGlobal(PropertyValue::Float("_Gain".into(), 7.0))
    );
    assert!(matches!(
        cleared.work[1],
        OffscreenWork::Blit { pass: 2, .. }
    ));

    record_blit(world, target, 3);
    let next = take_graphics_snapshot(world).unwrap();
    assert_blit_take(&next, target, 8, 3);
    assert_eq!(
        next.global.as_ref().unwrap().properties.float("_Gain"),
        Some(7.0)
    );
    assert_eq!(start.properties.float("_Gain"), None);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
    assert_eq!(unsafe { disunity_world_destroy(world) }.code, 0);
}
