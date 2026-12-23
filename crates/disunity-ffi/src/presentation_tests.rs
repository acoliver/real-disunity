use super::*;
use crate::assets::{disunity_asset_alive, disunity_asset_create, disunity_asset_destroy};
use worldrunner_world_simulation::{
    ObjectDesc,
    presentation::{Camera, Sprite, SpritePlacement},
    tilemap::{Tile, TileCell, TileLayout, Tilemap},
};

#[test]
fn asset_liveness_observations_preserve_the_accepted_presentation_token() {
    let world = fixture();
    assert_eq!(disunity_asset_create(world, 71).code, 0);
    let mut request = DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 80,
        viewport_height: 40,
        glyph_floor: 18,
        ..Default::default()
    };
    let mut header = DisunityPresentation::default();
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(request.status, 0);
    let accepted_token = request.token;

    for (identity, expected) in [(71, 1), (72, 0)] {
        let mut alive = u32::MAX;
        assert_eq!(
            unsafe { disunity_asset_alive(world, identity, &mut alive) }.code,
            0
        );
        assert_eq!(alive, expected);
    }

    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(request.status, 1);
    assert_eq!(request.token, accepted_token);

    assert_eq!(disunity_asset_create(world, 72).code, 0);
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(
        request.status, 1,
        "a script asset is not an input of the frame"
    );

    assert_eq!(disunity_asset_destroy(world, 72).code, 0);
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(
        request.status, 1,
        "a script asset is not an input of the frame"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn prepare_from_base_returns_full_then_same_and_recovers_after_feed_change() {
    let world = fixture();
    let mut request = DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 80,
        viewport_height: 40,
        glyph_floor: 18,
        ..Default::default()
    };
    let mut header = DisunityPresentation::default();
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(request.status, 0);
    assert_ne!(request.token, 0);
    let mut quad = DisunityQuad::default();
    assert_eq!(
        unsafe { disunity_presentation_quad(world, 0, &mut quad) }.code,
        0
    );
    assert_ne!(
        unsafe { disunity_presentation_quad(world, 99, &mut quad) }.code,
        0
    );
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(request.status, 1);
    {
        let mut store = crate::lock_store();
        store
            .session_mut(world)
            .unwrap()
            .native
            .create_object(ObjectDesc::default())
            .unwrap();
    }
    assert_eq!(
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) }.code,
        0
    );
    assert_eq!(request.status, 2);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn prepared_native_frame_keeps_tiles_camera_clear_and_releases_on_unload() {
    let world = fixture();
    let mut header = DisunityPresentation::default();
    assert_eq!(
        unsafe { disunity_presentation_prepare(world, 80, 40, 18, &mut header) }.code,
        0
    );
    assert_eq!((header.present, header.quads, header.textures), (1, 1, 0));
    assert_eq!(
        [header.r, header.g, header.b, header.a],
        [0.1, 0.2, 0.3, 0.25]
    );
    let mut quad = DisunityQuad::default();
    assert_eq!(
        unsafe { disunity_presentation_quad(world, 0, &mut quad) }.code,
        0
    );
    assert_eq!(quad.texture, 17);
    assert_eq!([quad.p0_x, quad.p0_y, quad.p0_z], [2.5, 0., 2.5]);
    assert_eq!([quad.r, quad.g, quad.b, quad.a], [0.2, 0.4, 0.6, 0.5]);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
    assert_ne!(
        unsafe { disunity_presentation_quad(world, 0, &mut quad) }.code,
        0
    );
}

fn fixture() -> u64 {
    {
        let mut store = crate::lock_store();
        let world = crate::store::create_world(&mut store).unwrap();
        let session = store.session_mut(world).unwrap();
        let camera = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .add_component(
                camera,
                ComponentDesc::Camera(Camera {
                    background: [0.1, 0.2, 0.3, 0.25],
                    ..Default::default()
                }),
            )
            .unwrap();
        let object = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .add_component(
                object,
                ComponentDesc::Tilemap(Tilemap {
                    layout: TileLayout {
                        tile_anchor: glam::Vec2::ZERO,
                        ..Default::default()
                    },
                    tiles: vec![Tile {
                        sprite: Some(Sprite {
                            identity: 0,
                            texture: 17,
                            rect: [0., 0., 2., 2.],
                            pivot: [0.25, 0.75],
                            pixels_per_unit: 1.,
                            texture_size: [2, 2],
                            placement: SpritePlacement::FullRect,
                        }),
                        color: [0.2, 0.4, 0.6, 0.5],
                        ..Default::default()
                    }],
                    cells: vec![TileCell {
                        position: [3, 4],
                        tile: 0,
                    }],
                    ..Default::default()
                }),
            )
            .unwrap();
        world
    }
}

fn quad_with(
    texture: Option<u64>,
) -> worldrunner_world_simulation::presentation::extraction::SpriteQuad {
    use worldrunner_world_simulation::presentation::{SpriteLighting, extraction::SpriteQuad};
    SpriteQuad {
        lighting: SpriteLighting::Unlit,
        overlay: false,
        corners: [[0.; 3]; 4],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        texture,
        sorting_layer: 0,
        sorting_order: 0,
        sort_key: worldrunner_world_simulation::DrawSortKey::ungrouped(0, 0),
    }
}

#[test]
fn glyph_textures_start_above_scene_textures_and_below_the_player_range() {
    let player = crate::textures::FIRST_PLAYER_TEXTURE;
    assert_eq!(next_glyph_texture(&[], 18), Some(18));
    assert_eq!(next_glyph_texture(&[quad_with(Some(40))], 18), Some(41));
    assert_eq!(next_glyph_texture(&[quad_with(Some(3))], 18), Some(18));
    let shown = [
        quad_with(Some(40)),
        quad_with(Some(player + 5)),
        quad_with(None),
    ];
    assert_eq!(
        next_glyph_texture(&shown, 18),
        Some(41),
        "a player texture does not raise it"
    );
    assert_eq!(
        next_glyph_texture(&[quad_with(Some(player + 5))], 18),
        Some(18)
    );
    assert_eq!(
        next_glyph_texture(&[quad_with(Some(player - 1))], 18),
        Some(player)
    );
}

mod mesh_objects {
    use super::*;
    use crate::graphics::{
        disunity_material_create, disunity_mesh_renderer_materials_write, disunity_shader_create,
    };
    use crate::graphics_properties::{
        DisunityTextureSlot, disunity_shader_texture_write, disunity_shader_vector_write,
    };
    use crate::mesh_renderer::{
        DisunityDrawnMaterial, DisunityMeshRenderer, disunity_mesh_filter_create,
        disunity_mesh_filter_drawn_write, disunity_mesh_renderer_create,
        disunity_mesh_renderer_read, disunity_mesh_renderer_write,
    };
    use worldrunner_world_simulation::{
        LocalTransform, MeshFilter, MeshRenderer, presentation::Camera,
    };

    const MESH: u64 = (1 << 41) + 2;

    /// A world with a camera and one mesh object known to the ABI as object 7.
    fn world_with_mesh_object() -> u64 {
        let mut store = crate::lock_store();
        let world = crate::store::create_world(&mut store).unwrap();
        let session = store.session_mut(world).unwrap();
        let camera = session.native.create_object(ObjectDesc::default()).unwrap();
        let camera_desc = ComponentDesc::Camera(Camera::default());
        session.native.add_component(camera, camera_desc).unwrap();
        let object = session
            .native
            .create_object(ObjectDesc {
                local_transform: LocalTransform {
                    translation: glam::Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
        session.objects.insert(7, object);
        let filter = MeshFilter {
            mesh: 4,
            drawn_mesh: MESH,
        };
        let renderer = MeshRenderer {
            material_count: 2,
            ..Default::default()
        };
        let session = store.session_mut(world).unwrap();
        for desc in [
            ComponentDesc::MeshFilter(filter),
            ComponentDesc::MeshRenderer(renderer),
        ] {
            session.native.add_component(object, desc).unwrap();
        }
        world
    }

    fn prepare(world: u64) -> DisunityPresentation {
        let mut header = DisunityPresentation::default();
        let result = unsafe { disunity_presentation_prepare(world, 80, 40, 18, &mut header) };
        assert_eq!(result.code, 0);
        header
    }

    fn mesh_object(
        world: u64,
        index: u32,
        capacity: usize,
    ) -> (
        DisunityResult,
        DisunityMeshObject,
        DisunityMatrix,
        Vec<DisunityDrawnMaterial>,
    ) {
        let mut object = DisunityMeshObject::default();
        let mut matrix = DisunityMatrix::default();
        let mut slots = vec![DisunityDrawnMaterial::default(); capacity];
        let pointer = if capacity == 0 {
            std::ptr::null_mut()
        } else {
            slots.as_mut_ptr()
        };
        let result = unsafe {
            disunity_presentation_mesh_object(
                world,
                index,
                &mut object,
                &mut matrix,
                pointer,
                u32::try_from(capacity).unwrap(),
            )
        };
        (result, object, matrix, slots)
    }

    #[test]
    fn rereading_unchanged_rows_shares_their_slot_storage() {
        let world = world_with_mesh_object();
        prepare(world);
        let first = prepared_mesh_objects(world, 1).unwrap();
        let second = prepared_mesh_objects(world, 1).unwrap();
        assert!(!first[0].slots.is_empty());
        assert!(
            std::ptr::eq(first[0].slots.as_ptr(), second[0].slots.as_ptr()),
            "a read of an unchanged row copies no slots"
        );
    }

    #[test]
    fn one_read_preserves_prepared_mesh_order_slots_and_edits() {
        use crate::store::STORE_LOCKS;
        use worldrunner_world_simulation::DrawnMaterial;

        let world = world_with_mesh_object();
        prepare(world);
        let tint = DrawnMaterial {
            color: [0.2, 0.4, 0.6, 0.8],
            texture: (1 << 40) + 9,
        };
        let (first, second) = {
            let mut store = crate::lock_store();
            let session = store.session_mut(world).unwrap();
            let other = session.native.create_object(ObjectDesc::default()).unwrap();
            session.objects.insert(3, other);
            let mut row = session.mesh_objects[0].as_ref().clone();
            let edited = std::sync::Arc::make_mut(&mut session.mesh_objects[0]);
            let mut slots = edited.slots.to_vec();
            slots[1] = tint;
            edited.slots = slots.into();
            row.object = other;
            row.local_to_world[12] = -4.;
            row.slots = std::sync::Arc::from([]);
            let matrices = (session.mesh_objects[0].local_to_world, row.local_to_world);
            session.mesh_objects.push(std::sync::Arc::new(row));
            matrices
        };
        let before = STORE_LOCKS.get();
        let rows = prepared_mesh_objects(world, 2).unwrap();
        let reads = STORE_LOCKS.get() - before;
        assert_eq!((rows[0].object, rows[1].object), (7, 3));
        assert_eq!((rows[0].mesh, rows[1].mesh), (MESH, MESH));
        assert_eq!(
            (rows[0].local_to_world, rows[1].local_to_world),
            (first, second)
        );
        assert_eq!(*rows[0].slots, [DrawnMaterial::default(), tint]);
        assert!(rows[1].slots.is_empty());
        assert_eq!(prepared_mesh_objects(world, 1).unwrap(), rows[..1]);
        let error = prepared_mesh_objects(world, 3).unwrap_err();
        let message = crate::store::last_error(world).unwrap().unwrap();
        assert_eq!(error, mesh_object(world, 2, 0).0);
        assert_eq!(crate::store::last_error(world).unwrap(), Some(message));
        prepare(world);
        let fresh = prepared_mesh_objects(world, 1).unwrap();
        assert_eq!(*fresh[0].slots, [DrawnMaterial::default(); 2]);
        assert_eq!(rows[0].slots[1], tint);
        let before = STORE_LOCKS.get();
        assert!(prepared_mesh_objects(world, 0).unwrap().is_empty());
        assert_eq!(STORE_LOCKS.get(), before);
        assert_eq!(reads, 1, "one session read for all prepared rows");
    }

    #[test]
    fn a_prepared_frame_lists_its_mesh_objects_with_matrix_and_slots() {
        let world = world_with_mesh_object();
        assert_eq!(prepare(world).mesh_objects, 1);
        let (result, object, matrix, slots) = mesh_object(world, 0, 2);
        assert_eq!(result.code, 0);
        assert_eq!(
            (object.object, object.mesh, object.slot_count),
            (7, MESH, 2)
        );
        assert_eq!([matrix.m12, matrix.m13, matrix.m14], [1.0, -3.0, 2.0]);
        for slot in slots {
            let white = DisunityDrawnMaterial {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                texture: 0,
            };
            assert_eq!(slot, white, "a slot with no world material draws white");
        }
    }

    #[test]
    fn a_zero_capacity_reports_the_slot_count_and_a_small_one_is_rejected() {
        let world = world_with_mesh_object();
        prepare(world);
        let (result, object, _, _) = mesh_object(world, 0, 0);
        assert_eq!((result.code, object.slot_count), (0, 2));
        assert_ne!(mesh_object(world, 0, 1).0.code, 0);
    }

    #[test]
    fn an_index_past_the_frame_or_before_any_frame_is_rejected() {
        let world = world_with_mesh_object();
        assert_ne!(mesh_object(world, 0, 0).0.code, 0, "nothing prepared yet");
        prepare(world);
        assert_ne!(mesh_object(world, 1, 0).0.code, 0);
    }

    /// A world, built through the ABI, with one renderer of one slot whose world material holds no
    /// value yet. Returns the world and the material.
    fn abi_world_with_material_slot() -> (u64, u64) {
        let (mut world, mut object, mut filter, mut renderer) = (0, 0, 0, 0);
        let (mut shader, mut material) = (0, 0);
        unsafe {
            assert_eq!(crate::abi::disunity_world_create(&mut world).code, 0);
            assert_eq!(
                crate::abi::disunity_gameobject_create(world, &mut object).code,
                0
            );
            let made = disunity_mesh_filter_create(world, object, &mut filter);
            assert_eq!(made.code, 0);
            assert_eq!(
                disunity_mesh_filter_drawn_write(world, filter, MESH).code,
                0
            );
            let made = disunity_mesh_renderer_create(world, object, 0, &mut renderer);
            assert_eq!(made.code, 0);
            let mut value: DisunityMeshRenderer = std::mem::zeroed();
            assert_eq!(
                disunity_mesh_renderer_read(world, renderer, &mut value).code,
                0
            );
            value.material_count = 1;
            assert_eq!(
                disunity_mesh_renderer_write(world, renderer, &value).code,
                0
            );
            let made = disunity_shader_create(world, b"Lit".as_ptr(), 3, &mut shader);
            assert_eq!(made.code, 0);
            assert_eq!(
                disunity_material_create(world, shader, &mut material).code,
                0
            );
            let slots = [material];
            let linked = disunity_mesh_renderer_materials_write(world, renderer, slots.as_ptr(), 1);
            assert_eq!(linked.code, 0);
        }
        (world, material)
    }

    fn set_material_vector(world: u64, material: u64, name: &str, value: [f32; 4]) {
        let result = unsafe {
            disunity_shader_vector_write(world, 0, material, name.as_ptr(), 6, value.as_ptr())
        };
        assert_eq!(result.code, 0);
    }

    fn set_material_texture(world: u64, material: u64, texture: u64) {
        let slot = DisunityTextureSlot {
            kind: 1,
            texture,
            scale_x: 1.0,
            scale_y: 1.0,
            ..Default::default()
        };
        let name = "_MainTex";
        let result =
            unsafe { disunity_shader_texture_write(world, 0, material, name.as_ptr(), 8, &slot) };
        assert_eq!(result.code, 0);
    }

    #[test]
    fn a_material_changed_after_the_slot_took_it_is_what_the_frame_draws() {
        let (world, material) = abi_world_with_material_slot();
        set_material_vector(world, material, "_Color", [0.2, 0.4, 0.6, 0.8]);
        set_material_texture(world, material, (1 << 40) + 9);
        assert_eq!(prepare(world).mesh_objects, 1);
        let (result, _, _, slots) = mesh_object(world, 0, 1);
        assert_eq!(result.code, 0);
        let expected = DisunityDrawnMaterial {
            r: 0.2,
            g: 0.4,
            b: 0.6,
            a: 0.8,
            texture: (1 << 40) + 9,
        };
        assert_eq!(slots[0], expected);

        set_material_vector(world, material, "_Color", [0.9, 0.8, 0.7, 0.6]);
        prepare(world);
        let (_, _, _, slots) = mesh_object(world, 0, 1);
        assert_eq!((slots[0].r, slots[0].a), (0.9, 0.6));
    }

    #[test]
    fn a_frame_without_mesh_objects_lists_none() {
        let world = fixture();
        assert_eq!(prepare(world).mesh_objects, 0);
    }
}

/// The camera selection cache through the real ABI. Two prepares warm the cached selection;
/// deactivating the multi-component parent of the screen camera must present the fallback
/// camera, and reactivating it must restore the child camera's clear, pose and lens.
mod camera_cache {
    use super::*;
    use crate::hierarchy::{disunity_gameobject_set_active, disunity_transform_parent};
    use worldrunner_world_simulation::{
        LocalTransform, ObjectHandle,
        presentation::{CameraClear, Projection, SpriteRenderer},
    };

    fn prepare(world: u64) -> DisunityPresentation {
        let mut header = DisunityPresentation::default();
        let result = unsafe { disunity_presentation_prepare(world, 80, 40, 18, &mut header) };
        assert_eq!(result.code, 0);
        header
    }

    struct Fixture {
        world: u64,
        parent: u64,
        child: u64,
    }

    /// A fallback camera at (-3, 1, 2) that keeps a lower camera's output, and a perspective
    /// camera on a child of a parent that also carries a light, with one sprite at (2, 3, 4) on a
    /// fourth object. The child's local pose puts its world pose at (1, 2, 3), the view basis
    /// flips the header's y and z to (1, -3, 2), and the sprite sits at the child's world pose.
    fn fixture() -> Fixture {
        let mut store = crate::lock_store();
        let world = crate::store::create_world(&mut store).unwrap();
        let (parent, parent_object) = object(&mut store, world, [4., 5., 6.]);
        let (_fallback, fallback_object) = object(&mut store, world, [-3., 1., 2.]);
        let (child, child_object) = object(&mut store, world, [-3., -3., -3.]);
        let (_sprite_owner, sprite_object) = object(&mut store, world, [1., 2., 3.]);
        let session = store.session_mut(world).unwrap();
        let light =
            ComponentDesc::Light(worldrunner_world_simulation::presentation::Light::default());
        let camera = ComponentDesc::Camera(Camera {
            background: [0.1, 0.2, 0.3, 0.4],
            depth: -5,
            clear: CameraClear::DepthOnly,
            ..Default::default()
        });
        let perspective = ComponentDesc::Camera(Camera {
            projection: Projection::Perspective,
            half_height: 7.,
            field_of_view: 90.,
            near: 0.5,
            far: 250.,
            depth: 10,
            ..Default::default()
        });
        let sprite = ComponentDesc::Sprite(SpriteRenderer {
            sprite: Some(
                Sprite {
                    identity: 0,
                    texture: 21,
                    rect: [0., 0., 2., 2.],
                    pivot: [0.5, 0.5],
                    pixels_per_unit: 1.,
                    texture_size: [2, 2],
                    placement: SpritePlacement::FullRect,
                }
                .register()
                .unwrap(),
            ),
            color: [0.2, 0.4, 0.6, 0.5],
            ..Default::default()
        });
        session.native.add_component(parent_object, light).unwrap();
        session
            .native
            .add_component(child_object, perspective)
            .unwrap();
        session
            .native
            .add_component(fallback_object, camera)
            .unwrap();
        session.native.add_component(sprite_object, sprite).unwrap();
        Fixture {
            world,
            parent,
            child,
        }
    }

    fn object(store: &mut crate::store::Store, world: u64, at: [f32; 3]) -> (u64, ObjectHandle) {
        let object = store
            .session_mut(world)
            .unwrap()
            .native
            .create_object(ObjectDesc {
                local_transform: LocalTransform {
                    translation: glam::Vec3::from_array(at),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
        let identity = u64::try_from(store.session_mut(world).unwrap().objects.len() + 1).unwrap();
        store
            .session_mut(world)
            .unwrap()
            .objects
            .insert(identity, object);
        (identity, object)
    }

    #[test]
    fn cached_selection_falls_back_to_the_other_camera_and_is_restored() {
        let fixture = fixture();
        let world = fixture.world;
        let mut parented = crate::scheduling::DisunityAdvance::default();
        assert_eq!(
            unsafe {
                disunity_transform_parent(world, fixture.child, fixture.parent, 0, &mut parented)
            }
            .code,
            0
        );
        let warm = prepare(world);
        assert_eq!(
            warm.present, 1,
            "the first prepare already presents the child camera"
        );
        let prepared = prepare(world);
        assert_cameras_equivalent(&prepared, &warm);
        assert_eq!(
            [prepared.eye_x, prepared.eye_y, prepared.eye_z],
            [1., -3., 2.],
            "the child camera's pose warms the cache"
        );
        assert_eq!(prepared.lens, 1);
        assert!((prepared.vertical_fov - std::f64::consts::FRAC_PI_2).abs() < 1e-6);

        set_active(world, fixture.parent, false);
        let fallback = prepare(world);
        assert_eq!(
            [fallback.eye_x, fallback.eye_y, fallback.eye_z],
            [-3., -2., 1.],
            "the fallback camera presents while the parent is inactive"
        );
        assert_eq!(
            [fallback.r, fallback.g, fallback.b, fallback.a],
            [0.1, 0.2, 0.3, 0.4],
            "the fallback camera's clear replaces the cached one"
        );
        assert_eq!(fallback.lens, 0);
        assert_eq!(fallback.half_height, 5.);
        assert_eq!(
            fallback.quads, 1,
            "the sprite still draws under the fallback camera"
        );
        let mut quad = DisunityQuad::default();
        assert_eq!(
            unsafe { disunity_presentation_quad(world, 0, &mut quad) }.code,
            0
        );
        assert_eq!(quad.texture, 21);

        set_active(world, fixture.parent, true);
        let restored = prepare(world);
        assert_cameras_equivalent(&restored, &warm);
        assert_eq!(
            restored.quads, 1,
            "the sprite draws under the restored camera"
        );
        let mut quad = DisunityQuad::default();
        assert_eq!(
            unsafe { disunity_presentation_quad(world, 0, &mut quad) }.code,
            0
        );
        assert_eq!(quad.texture, 21);
        assert_eq!([quad.r, quad.g, quad.b, quad.a], [0.2, 0.4, 0.6, 0.5]);
        assert_eq!([quad.p0_x, quad.p0_y, quad.p0_z], [0., -3., 1.]);
    }

    fn assert_cameras_equivalent(a: &DisunityPresentation, b: &DisunityPresentation) {
        assert_eq!((a.present, a.lens), (1, 1));
        assert_eq!(
            [
                a.eye_x,
                a.eye_y,
                a.eye_z,
                a.forward_x,
                a.forward_y,
                a.forward_z,
                a.up_x,
                a.up_y,
                a.up_z,
                a.half_height,
                a.near,
                a.far,
                a.vertical_fov,
                a.r,
                a.g,
                a.b,
                a.a
            ],
            [
                b.eye_x,
                b.eye_y,
                b.eye_z,
                b.forward_x,
                b.forward_y,
                b.forward_z,
                b.up_x,
                b.up_y,
                b.up_z,
                b.half_height,
                b.near,
                b.far,
                b.vertical_fov,
                b.r,
                b.g,
                b.b,
                b.a
            ],
            "the restored camera matches the warmed frame"
        );
    }

    fn set_active(world: u64, object: u64, active: bool) {
        let mut work = crate::scheduling::DisunityAdvance::default();
        assert_eq!(
            unsafe { disunity_gameobject_set_active(world, object, u32::from(active), &mut work) }
                .code,
            0
        );
    }
}
