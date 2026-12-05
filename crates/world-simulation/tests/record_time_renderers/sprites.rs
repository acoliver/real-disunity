use super::*;
use worldrunner_world_simulation::graphics::{MaterialEdit, RendererView, TextureRef, TextureSlot};
use worldrunner_world_simulation::presentation::{Sprite, SpritePlacement, SpriteRenderer};

fn state() -> SpriteRenderer {
    SpriteRenderer {
        sprite: Some(Sprite {
            identity: 0,
            texture: 71,
            rect: [8., 4., 12., 8.],
            pivot: [0.25, 0.75],
            pixels_per_unit: 4.,
            texture_size: [32, 16],
            placement: SpritePlacement::Trimmed {
                size: [20., 12.],
                offset: [3., 2.],
            },
        }),
        ..SpriteRenderer::default()
    }
}

fn add(world: &mut World, layer: u8, renderer: SpriteRenderer) -> (ObjectHandle, ComponentHandle) {
    let object = world
        .create_object(ObjectDesc {
            layer,
            ..ObjectDesc::default()
        })
        .unwrap();
    let handle = world
        .add_component(object, ComponentDesc::Sprite(renderer))
        .unwrap();
    (object, handle)
}

fn write(scene: &mut Scene, handle: ComponentHandle, renderer: &SpriteRenderer) {
    scene
        .world
        .set_component(handle, ComponentDesc::Sprite(renderer.clone()))
        .unwrap();
}

#[test]
fn sprite_membership_is_recorded_but_the_latest_surviving_view_is_shared() {
    let mut scene = scene();
    renderer(&mut scene.world, 0, MESH, vec![]);
    let (object, handle) = add(&mut scene.world, 6, state());
    let (destroyed, _) = add(&mut scene.world, 6, state());
    let (_, cleared) = add(&mut scene.world, 6, state());
    let (_, _) = add(&mut scene.world, 6, SpriteRenderer::default());
    let (_, _) = add(
        &mut scene.world,
        6,
        SpriteRenderer {
            draw_mode: 1,
            ..state()
        },
    );
    let parent = scene
        .world
        .create_object(ObjectDesc {
            local_transform: LocalTransform {
                scale: Vec3::new(2., 4., -3.),
                ..LocalTransform::default()
            },
            ..ObjectDesc::default()
        })
        .unwrap();
    scene
        .world
        .set_parent(object, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    scene.render();
    cull(&mut scene, 1, 1 << 6);
    cull(&mut scene, 2, 1 << 7);
    scene.world.set_layer(object, 7).unwrap();
    cull(&mut scene, 3, 1 << 7);
    let edited = edit_payload(&mut scene, object, handle);
    cull(&mut scene, 4, 1 << 7);
    write(
        &mut scene,
        handle,
        &SpriteRenderer {
            enabled: false,
            ..edited.clone()
        },
    );
    cull(&mut scene, 5, 1 << 7);
    write(
        &mut scene,
        handle,
        &SpriteRenderer {
            force_rendering_off: true,
            ..edited.clone()
        },
    );
    cull(&mut scene, 6, 1 << 7);
    scene.world.destroy_object(destroyed).unwrap();
    write(&mut scene, cleared, &SpriteRenderer::default());
    let frame = snapshot(&mut scene.world);
    let counts: Vec<_> = (0..7)
        .map(|i| frame.record_renderers(i).unwrap().len())
        .collect();
    assert_eq!(counts, [2, 1, 0, 1, 1, 0, 0]);
    assert_eq!(frame.record_sets[&3], frame.record_sets[&4]);
    assert_ne!(frame.record_sets[&4], frame.record_sets[&5]);
    assert_eq!(frame.renderers.len(), 2);
    let sprite = &frame.renderers[frame.record_renderers(1).unwrap()[0] as usize];
    assert_view(sprite, handle, edited.material.unwrap());
    assert!(frame.materials.contains_key(&edited.material.unwrap()));
}

fn edit_payload(
    scene: &mut Scene,
    object: ObjectHandle,
    handle: ComponentHandle,
) -> SpriteRenderer {
    scene
        .world
        .set_local_transform(
            object,
            LocalTransform {
                translation: Vec3::new(3., 2., 1.),
                rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
                scale: Vec3::new(-1., 2., 1.),
            },
        )
        .unwrap();
    let shader = shader(&mut scene.world, "SpriteTest");
    let material = material(&mut scene.world, shader);
    scene
        .world
        .edit_material(
            material,
            MaterialEdit::Property(PropertyValue::Vector("_Color".into(), [1.; 4])),
        )
        .unwrap();
    let mut edited = SpriteRenderer {
        material: Some(material),
        flip_x: true,
        color: [0.25, 0.5, 0.75, 0.],
        sorting_layer: -9,
        sorting_order: 13,
        rendering_layer_mask: 0x4000,
        ..state()
    };
    edited.sprite.as_mut().unwrap().texture = 72;
    write(scene, handle, &edited);
    edited
}

fn assert_view(
    view: &RendererView,
    handle: ComponentHandle,
    material: worldrunner_world_simulation::graphics::MaterialId,
) {
    let RendererMesh::Generated {
        component,
        geometry,
        tint,
        colour,
        sort_origin,
    } = &view.mesh
    else {
        panic!("expected indexed sprite geometry");
    };
    assert_eq!(*component, handle);
    assert_eq!(
        *colour,
        worldrunner_world_simulation::graphics::GeneratedColour::CanvasGamma
    );
    assert_eq!(
        sort_origin.map(f32::to_bits),
        [6_f32, 8., -3.].map(f32::to_bits)
    );
    let basis = std::f32::consts::FRAC_1_SQRT_2;
    let expected = [
        -2. * basis,
        -4. * basis,
        0.,
        0.,
        -4. * basis,
        8. * basis,
        0.,
        0.,
        0.,
        0.,
        -3.,
        0.,
        6.,
        8.,
        -3.,
        1.,
    ];
    for (actual, expected) in view.local_to_world.into_iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 0.000_01,
            "{actual} != {expected}"
        );
    }
    assert_eq!(
        tint.map(f32::to_bits),
        [0.25_f32, 0.5, 0.75, 0.].map(f32::to_bits)
    );
    assert_eq!(view.materials, [Some(material)]);
    assert_eq!(
        view.slot_blocks[&0].textures[0].1.texture,
        TextureRef::Asset(72)
    );
    assert_eq!(view.slot_blocks[&0].textures.len(), 1);
    assert_eq!(view.shadow_casting_mode, 0);
    assert_eq!(view.render_queue, None);
    assert_eq!((view.layer, view.rendering_layer_mask), (7, 0x4000));
    assert_eq!((view.sorting_layer, view.sorting_order), (-9, 13));
    assert_eq!(geometry.indices(), [0, 1, 2, 0, 2, 3]);
    let vertices: Vec<_> = geometry
        .vertices()
        .iter()
        .map(|v| (v.position, v.uv, v.color, v.normal))
        .collect();
    assert_eq!(
        vertices,
        [
            ([0.5, -1.75, 0.], [0.25, 0.25], [1.; 4], [0., 0., -1.]),
            ([-2.5, -1.75, 0.], [0.625, 0.25], [1.; 4], [0., 0., -1.]),
            ([-2.5, 0.25, 0.], [0.625, 0.75], [1.; 4], [0., 0., -1.]),
            ([0.5, 0.25, 0.], [0.25, 0.75], [1.; 4], [0., 0., -1.]),
        ]
    );
}

#[test]
fn a_captured_sprite_and_its_slot_texture_cross_the_wire() {
    let mut scene = scene();
    let shader = shader(&mut scene.world, "SpriteWire");
    let material = material(&mut scene.world, shader);
    let (_, handle) = add(
        &mut scene.world,
        2,
        SpriteRenderer {
            material: Some(material),
            flip_y: true,
            ..state()
        },
    );
    cull(&mut scene, 1, 1 << 2);
    let frame = snapshot(&mut scene.world);
    let packet = encode(&frame).unwrap();
    let decoded = decode(&packet).unwrap();
    assert_eq!(decoded, frame);
    assert_eq!(decoded.record_renderers(0), Some([0].as_slice()));
    let RendererMesh::Generated { component, .. } = decoded.renderers[0].mesh else {
        panic!("sprite lost its mesh")
    };
    assert_eq!(component, handle);
    assert_eq!(decoded.renderers[0].materials, [Some(material)]);
    assert_eq!(
        decoded.renderers[0].slot_blocks[&0].textures[0].1,
        TextureSlot {
            texture: TextureRef::Asset(71),
            ..TextureSlot::default()
        }
    );
    let mut previous = packet;
    previous[4..8].copy_from_slice(&26_u32.to_le_bytes());
    assert_eq!(decode(&previous), Err(WireError::UnknownVersion(26)));
}
