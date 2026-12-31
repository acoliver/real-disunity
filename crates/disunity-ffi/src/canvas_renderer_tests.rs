use super::*;
use crate::abi::disunity_gameobject_create;

fn renderer_world() -> (u64, u64) {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let (mut object, mut handle) = (0, 0);
    unsafe {
        assert_eq!(disunity_gameobject_create(world, &mut object).code, 0);
        let created = disunity_canvas_renderer_create(world, object, &mut handle);
        assert_eq!(created.code, 0);
    }
    (world, handle)
}

fn held(world: u64, handle: u64) -> CanvasRenderer {
    let store = crate::lock_store();
    let session = store.session(world).unwrap();
    renderer(session, handle).unwrap().1
}

fn set_count(world: u64, handle: u64, count: u32) {
    let value = DisunityCanvasRenderer {
        material_count: count,
        pop_material_count: count,
        ..DisunityCanvasRenderer::default()
    };
    assert_eq!(
        unsafe { disunity_canvas_renderer_write(world, handle, &value) }.code,
        0
    );
}

#[test]
fn a_material_write_stores_the_world_material_and_clears_it_past_the_count() {
    let (world, handle) = renderer_world();
    let id = (2 << 32) | 4;
    set_count(world, handle, 2);
    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 0, 0, 7, id).code,
        0
    );
    let stored = held(world, handle);
    assert_eq!(stored.materials[0], 7);
    assert_eq!(stored.world_material, Some(MaterialId::from_bits(id)));

    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 1, 0, 8, id).code,
        0,
        "pop slot zero stores its world material"
    );
    assert_eq!(
        held(world, handle).pop_world_material,
        Some(MaterialId::from_bits(id))
    );
    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 1, 0, 0, 0).code,
        0,
        "zero clears the pop world material"
    );
    assert_eq!(held(world, handle).pop_world_material, None);
    let rejected = disunity_canvas_renderer_material_write(world, handle, 1, 1, 8, id);
    assert_ne!(
        rejected.code, 0,
        "pop slot one cannot hold a world material"
    );
    assert_eq!(held(world, handle), stored);

    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 1, 0, 8, id).code,
        0
    );
    set_count(world, handle, 0);
    let emptied = held(world, handle);
    assert_eq!((emptied.materials[0], emptied.world_material), (0, None));
    assert_eq!(
        emptied.pop_world_material, None,
        "a count of zero clears the pop slot"
    );

    set_count(world, handle, 1);
    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 0, 0, 7, id).code,
        0
    );
    assert_eq!(
        disunity_canvas_renderer_material_write(world, handle, 0, 0, 0, 0).code,
        0
    );
    assert_eq!(
        held(world, handle).world_material,
        None,
        "zero clears the slot"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn sampled_texture_pairs_are_atomic_and_survive_settings_writes() {
    use crate::{
        canvas_geometry::{disunity_canvas_renderer_texture_write, texture_kind},
        graphics::{DisunityRenderTexture, disunity_render_texture_create},
        textures::FIRST_PLAYER_TEXTURE,
    };
    use worldrunner_world_simulation::{graphics::RenderTextureId, ui::UiTexture};

    let (world, handle) = renderer_world();
    let desc = DisunityRenderTexture {
        width: 8,
        height: 4,
        format: 8,
        mip_count: 1,
        filter: 1,
        aniso_level: 1,
        dimension: 2,
        volume_depth: 1,
        ..Default::default()
    };
    let mut target = 0;
    assert_eq!(
        unsafe { disunity_render_texture_create(world, &desc, &mut target) }.code,
        0
    );
    let write = |screen, screen_kind, authored, authored_kind| {
        disunity_canvas_renderer_texture_write(
            world,
            handle,
            screen,
            screen_kind,
            authored,
            authored_kind,
        )
        .code
    };
    let (image, render) = (texture_kind::IMAGE, texture_kind::TARGET);
    assert_eq!(write(FIRST_PLAYER_TEXTURE, image, target, render), 0);
    set_count(world, handle, 1);
    let stored = held(world, handle);
    assert_eq!(
        stored.graphic_texture,
        Some(UiTexture::Image(FIRST_PLAYER_TEXTURE))
    );
    assert_eq!(
        stored.authored_texture,
        Some(UiTexture::Target(RenderTextureId::from_bits(target)))
    );

    assert_ne!(write(0, image, 0, render), 0, "invalid authored target");
    assert_ne!(write(1, image, 0, image), 0, "invalid screen image");
    assert_eq!(held(world, handle), stored);

    assert_eq!(write(FIRST_PLAYER_TEXTURE, image, 0, image), 0);
    assert_eq!(held(world, handle).authored_texture, None);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}
