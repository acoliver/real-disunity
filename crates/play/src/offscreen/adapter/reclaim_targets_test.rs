use worldrunner_world_simulation::graphics::{
    OffscreenWork, PropertyValue, RenderTextureId, ShaderProperties, TextureRef,
};

use super::reclaim::named_targets;
use crate::offscreen::ids;
use crate::offscreen::tests::support::{
    IDENTITY, material, render_texture, set, set_global_in_earlier_take, shader, snapshot,
    texture_slot, world,
};

fn texture(name: &str, target: RenderTextureId) -> PropertyValue {
    PropertyValue::Texture(name.into(), texture_slot(TextureRef::Render(target)))
}

#[test]
fn named_targets_include_global_material_and_draw_block_references_only() {
    let mut world = world();
    let [global, material_target, per_draw, unreferenced] =
        std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    set_global_in_earlier_take(&mut world, texture("_GlobalTarget", global));
    let shader = shader(&mut world, "draw");
    let material = material(&mut world, shader);
    set(&mut world, material, texture("_Material", material_target));
    let mut block = ShaderProperties::default();
    block.set(texture("_PerDraw", per_draw)).unwrap();
    world
        .record_offscreen(OffscreenWork::DrawMesh {
            mesh: 1,
            matrix: IDENTITY,
            material,
            submesh: 0,
            pass: 0,
            block: Some(Box::new(block)),
            instances: 1,
        })
        .unwrap();
    let snapshot = snapshot(&mut world);
    assert_eq!(
        snapshot.work.len(),
        1,
        "the global is held from an earlier take"
    );
    let named = named_targets(&(&snapshot).into());

    assert_eq!(
        named,
        [global, material_target, per_draw]
            .map(ids::render_texture)
            .into()
    );
    assert!(!named.contains(&ids::render_texture(unreferenced)));
}
