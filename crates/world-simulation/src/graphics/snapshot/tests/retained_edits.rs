//! A localized edit to a captured renderer patches that renderer's entry in the retained table.
//! Every take is compared with a fresh reconstruction, so each case also proves the patched table
//! equals what a full read gives. The rebuild log says which section did the work.
use super::*;
use crate::{RendererKind, SkinRoot};

pub(super) struct Pair {
    pub(super) scene: Scene,
    pub(super) a: ObjectHandle,
    pub(super) a_renderer: ComponentHandle,
    a_filter: ComponentHandle,
    b: ObjectHandle,
    b_renderer: ComponentHandle,
    b_filter: ComponentHandle,
}

pub(super) fn mesh_object(
    world: &mut World,
    object: ObjectHandle,
    material: MaterialId,
) -> [ComponentHandle; 2] {
    let filter = world
        .add_component(
            object,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 3,
                drawn_mesh: 3,
            }),
        )
        .unwrap();
    let renderer = renderer_only(world, object, material);
    [renderer, filter]
}

fn renderer_only(world: &mut World, object: ObjectHandle, material: MaterialId) -> ComponentHandle {
    world
        .add_component(
            object,
            ComponentDesc::MeshRenderer(MeshRenderer {
                material_count: 1,
                slot_materials: vec![Some(material)],
                ..Default::default()
            }),
        )
        .unwrap()
}

/// Two captured renderers on separate objects, with the retained table already warm.
pub(super) fn pair() -> Pair {
    let mut scene = Scene::new();
    let a = object(&mut scene.world);
    let [a_renderer, a_filter] = mesh_object(&mut scene.world, a, scene.material);
    let b = object(&mut scene.world);
    let [b_renderer, b_filter] = mesh_object(&mut scene.world, b, scene.material);
    scene.frame();
    Pair {
        scene,
        a,
        a_renderer,
        a_filter,
        b,
        b_renderer,
        b_filter,
    }
}

fn renderer_work(scene: &Scene) -> Vec<&'static str> {
    scene
        .world
        .graphics
        .snapshot_rebuilds
        .iter()
        .copied()
        .filter(|section| section.starts_with("renderer"))
        .collect()
}

fn edit_renderer(world: &mut World, handle: ComponentHandle, edit: impl FnOnce(&mut MeshRenderer)) {
    let ComponentDesc::MeshRenderer(mut settings) = world.component(handle).unwrap().desc.clone()
    else {
        panic!("not a mesh renderer");
    };
    edit(&mut settings);
    world
        .set_component(handle, ComponentDesc::MeshRenderer(settings))
        .unwrap();
}

fn second_material(scene: &mut Scene) -> MaterialId {
    let shader = scene.world.material(scene.material).unwrap().shader;
    scene.world.create_material(shader).unwrap()
}

pub(super) fn x_of(view: &RendererView) -> u32 {
    view.local_to_world[12].to_bits()
}

#[test]
fn unrelated_object_churn_keeps_the_renderer_table() {
    let mut pair = pair();
    let first = pair.scene.frame();
    let world = &mut pair.scene.world;
    let loose = object(world);
    let holder = object(world);
    world
        .set_parent(loose, Some(holder), ParentSpace::KeepLocal)
        .unwrap();
    world.set_layer(loose, 5).unwrap();
    world.set_active(holder, false).unwrap();
    world.set_active(holder, true).unwrap();
    move_to(world, loose, Vec3::Y);
    let again = pair.scene.frame();
    assert_eq!(again.renderers, first.renderers);
    assert_eq!(again.renderer_sets, first.renderer_sets);
    assert_eq!(renderer_work(&pair.scene), [] as [&str; 0]);
}

#[test]
fn unrelated_object_removal_keeps_the_renderer_table() {
    let mut pair = pair();
    let loose = object(&mut pair.scene.world);
    pair.scene.frame();
    pair.scene.world.destroy_object(loose).unwrap();
    let replacement = object(&mut pair.scene.world);
    assert_eq!(loose.0.slot, replacement.0.slot);
    pair.scene.frame();
    assert_eq!(renderer_work(&pair.scene), [] as [&str; 0]);
}

#[test]
fn changing_one_renderers_material_patches_only_that_view() {
    let mut pair = pair();
    let first = pair.scene.frame();
    let other = second_material(&mut pair.scene);
    // Creating a material is a material-membership change; settle it before the edit.
    pair.scene.frame();
    edit_renderer(&mut pair.scene.world, pair.a_renderer, |settings| {
        settings.slot_materials = vec![Some(other)];
    });
    let edited = pair.scene.frame();
    assert_eq!(edited.renderers[0].materials, [Some(other)]);
    assert_eq!(edited.renderers[1], first.renderers[1]);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
    assert!(edited.materials.contains_key(&other));
    assert!(edited.materials.contains_key(&pair.scene.material));

    // The last renderer to use a material takes it out of the snapshot.
    edit_renderer(&mut pair.scene.world, pair.b_renderer, |settings| {
        settings.slot_materials = vec![Some(other)];
    });
    let moved = pair.scene.frame();
    assert!(!moved.materials.contains_key(&pair.scene.material));
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn sorting_and_property_block_edits_patch_only_that_view() {
    let mut pair = pair();
    let first = pair.scene.frame();
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Float("_Strength".into(), 4.0))
        .unwrap();
    edit_renderer(&mut pair.scene.world, pair.b_renderer, |settings| {
        settings.sorting_order = 9;
        settings.property_block = Some(block.clone());
        settings.render_queue = Some(3000);
    });
    let edited = pair.scene.frame();
    assert_eq!(edited.renderers[0], first.renderers[0]);
    assert_eq!(edited.renderers[1].sorting_order, 9);
    assert_eq!(edited.renderers[1].property_block, Some(block));
    assert_eq!(edited.renderers[1].render_queue, Some(3000));
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn changing_a_mesh_filter_patches_only_that_view() {
    let mut pair = pair();
    let first = pair.scene.frame();
    pair.scene
        .world
        .set_component(
            pair.a_filter,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 4,
                drawn_mesh: 4,
            }),
        )
        .unwrap();
    let edited = pair.scene.frame();
    assert_eq!(edited.renderers[0].mesh, RendererMesh::Asset(4));
    assert_eq!(edited.renderers[1], first.renderers[1]);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn a_renderer_named_by_several_records_is_patched_once_for_all() {
    let mut pair = pair();
    let second_object = object(&mut pair.scene.world);
    let second_camera = pair
        .scene
        .world
        .add_component(
            second_object,
            ComponentDesc::Camera(Camera {
                culling_mask: 1,
                ..Default::default()
            }),
        )
        .unwrap();
    let queue_both = |scene: &mut Scene| {
        for camera in [scene.camera, second_camera] {
            scene
                .world
                .record_offscreen(OffscreenWork::CameraRender {
                    camera,
                    target: scene.target,
                })
                .unwrap();
        }
        take(&mut scene.world)
    };
    let first = queue_both(&mut pair.scene);
    assert_eq!(first.renderer_sets.len(), 2);
    let again = queue_both(&mut pair.scene);
    assert_eq!(again.renderer_sets, first.renderer_sets);
    assert_eq!(renderer_work(&pair.scene), [] as [&str; 0]);
    edit_renderer(&mut pair.scene.world, pair.a_renderer, |settings| {
        settings.sorting_order = 7;
    });
    let edited = queue_both(&mut pair.scene);
    assert_eq!(edited.renderer_sets, first.renderer_sets);
    assert_eq!(edited.renderers.len(), 2);
    assert_eq!(edited.renderers[0].sorting_order, 7);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn an_ancestor_move_and_a_renderer_edit_in_one_frame_both_land() {
    let mut scene = Scene::new();
    let parent = object(&mut scene.world);
    let child = object(&mut scene.world);
    scene
        .world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let handle = renderer(&mut scene.world, child, scene.material);
    let peer = object(&mut scene.world);
    renderer(&mut scene.world, peer, scene.material);
    let first = scene.frame();
    move_to(&mut scene.world, parent, Vec3::X * 3.0);
    edit_renderer(&mut scene.world, handle, |settings| {
        settings.sorting_order = 2;
    });
    let edited = scene.frame();
    assert_eq!(x_of(&edited.renderers[0]), 3.0_f32.to_bits());
    assert_eq!(edited.renderers[0].sorting_order, 2);
    assert_eq!(edited.renderers[1], first.renderers[1]);
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
}

#[test]
fn a_prior_snapshot_keeps_the_views_it_was_taken_with() {
    let mut pair = pair();
    let held = pair.scene.frame();
    let before = held.renderers[0].clone();
    edit_renderer(&mut pair.scene.world, pair.a_renderer, |settings| {
        settings.sorting_order = 5;
    });
    let edited = pair.scene.frame();
    assert_eq!(held.renderers[0], before);
    assert_eq!(edited.renderers[0].sorting_order, 5);
    assert_ne!(held.renderers[0], edited.renderers[0]);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn repeated_edits_each_patch_the_current_view() {
    let mut pair = pair();
    for order in 1..=4 {
        edit_renderer(&mut pair.scene.world, pair.b_renderer, |settings| {
            settings.sorting_order = order;
        });
        let edited = pair.scene.frame();
        assert_eq!(edited.renderers[1].sorting_order, order);
        assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
    }
}

#[test]
fn membership_changes_merge_the_table() {
    let mut pair = pair();
    let added = object(&mut pair.scene.world);
    renderer(&mut pair.scene.world, added, pair.scene.material);
    assert_eq!(pair.scene.frame().renderers.len(), 3);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);

    pair.scene.world.set_active(pair.a, false).unwrap();
    let hidden = pair.scene.frame();
    assert_eq!(hidden.renderers.len(), 2);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);

    edit_renderer(&mut pair.scene.world, pair.b_renderer, |settings| {
        settings.switches.enabled = false;
    });
    assert_eq!(pair.scene.frame().renderers.len(), 1);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn a_removed_and_recycled_renderer_object_merges_the_table() {
    let mut pair = pair();
    pair.scene.world.destroy_object(pair.a).unwrap();
    let replacement = object(&mut pair.scene.world);
    assert_eq!(pair.a.0.slot, replacement.0.slot);
    let handle = renderer(&mut pair.scene.world, replacement, pair.scene.material);
    assert_ne!(handle, pair.a_renderer);
    move_to(&mut pair.scene.world, replacement, Vec3::Z * 2.0);
    let rebuilt = pair.scene.frame();
    assert_eq!(rebuilt.renderers.len(), 2);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn a_renderer_losing_its_mesh_merges_the_table() {
    let mut pair = pair();
    pair.scene.world.remove_component(pair.b_filter).unwrap();
    assert_eq!(pair.scene.frame().renderers.len(), 1);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn a_layer_change_patches_only_that_view() {
    let mut pair = pair();
    let first = pair.scene.frame();
    pair.scene.world.set_layer(pair.a, 2).unwrap();
    let layered = pair.scene.frame();
    assert_eq!(layered.renderers[0].layer, 2);
    assert_eq!(layered.renderers[1], first.renderers[1]);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);
}

#[test]
fn reparenting_a_captured_object_merges_the_table() {
    let mut pair = pair();
    let parent = object(&mut pair.scene.world);
    move_to(&mut pair.scene.world, parent, Vec3::X * 5.0);
    pair.scene
        .world
        .set_parent(pair.b, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let parented = pair.scene.frame();
    assert_eq!(x_of(&parented.renderers[1]), 5.0_f32.to_bits());
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn reparenting_replaces_the_ancestors_a_move_follows() {
    let mut pair = pair();
    let old = object(&mut pair.scene.world);
    let new = object(&mut pair.scene.world);
    pair.scene
        .world
        .set_parent(pair.a, Some(old), ParentSpace::KeepLocal)
        .unwrap();
    pair.scene.frame();
    move_to(&mut pair.scene.world, old, Vec3::X);
    pair.scene.frame();
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);

    pair.scene
        .world
        .set_parent(pair.a, Some(new), ParentSpace::KeepLocal)
        .unwrap();
    pair.scene.frame();
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);

    move_to(&mut pair.scene.world, new, Vec3::Y * 2.0);
    let followed = pair.scene.frame();
    assert_eq!(
        followed.renderers[0].local_to_world[13].to_bits(),
        2.0_f32.to_bits()
    );
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);

    move_to(&mut pair.scene.world, old, Vec3::Z * 9.0);
    let ignored = pair.scene.frame();
    assert_eq!(ignored.renderers, followed.renderers);
    assert_eq!(renderer_work(&pair.scene), [] as [&str; 0]);
}

fn sprite() -> crate::presentation::SpriteRenderer {
    crate::presentation::SpriteRenderer {
        sprite: Some(crate::presentation::Sprite {
            identity: 0,
            texture: 1,
            rect: [0., 0., 1., 1.],
            pivot: [0.5; 2],
            pixels_per_unit: 100.,
            texture_size: [1, 1],
            placement: crate::presentation::SpritePlacement::default(),
        }),
        ..Default::default()
    }
}

#[test]
fn a_sprite_edit_patches_only_that_view_and_a_pending_sprite_merges() {
    let mut pair = pair();
    let holder = object(&mut pair.scene.world);
    let handle = pair
        .scene
        .world
        .add_component(holder, ComponentDesc::Sprite(sprite()))
        .unwrap();
    pair.scene.frame();
    let first = pair.scene.frame();
    assert_eq!(renderer_work(&pair.scene), [] as [&str; 0]);
    pair.scene
        .world
        .set_component(
            handle,
            ComponentDesc::Sprite(crate::presentation::SpriteRenderer {
                color: [0.5, 1., 1., 1.],
                sorting_order: 3,
                ..sprite()
            }),
        )
        .unwrap();
    let edited = pair.scene.frame();
    assert_eq!(edited.renderers[..2], first.renderers[..2]);
    assert_eq!(edited.renderers[2].sorting_order, 3);
    assert_eq!(renderer_work(&pair.scene), ["renderer entries"]);

    pair.scene.world.destroy_component(handle).unwrap();
    assert_eq!(pair.scene.frame().renderers.len(), 2);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn a_group_edit_reaches_the_view_of_a_sprite_below_it() {
    let mut pair = pair();
    let world = &mut pair.scene.world;
    let owner = object(world);
    let holder = object(world);
    world
        .set_parent(holder, Some(owner), crate::ParentSpace::KeepLocal)
        .unwrap();
    let handle = world
        .add_component(holder, ComponentDesc::Sprite(sprite()))
        .unwrap();
    let group = world
        .add_component(
            owner,
            ComponentDesc::SortingGroup(crate::SortingGroup::default()),
        )
        .unwrap();
    let key = |frame: &GraphicsSnapshot| {
        let view = frame.renderers.iter().find(|view| view.component == handle);
        view.expect("the sprite's view").sort_key.clone()
    };
    let before = key(&pair.scene.frame());
    pair.scene
        .world
        .set_component(
            group,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: 5,
                ..Default::default()
            }),
        )
        .unwrap();
    assert!(key(&pair.scene.frame()) > before);
}

#[test]
fn a_pending_object_keeps_its_views_until_it_retires() {
    let mut pair = pair();
    pair.scene
        .world
        .destroy(pair.a, crate::DestroyWhen::EndOfFrame)
        .unwrap();
    // A pending mesh renderer is still drawn.
    assert_eq!(pair.scene.frame().renderers.len(), 2);
    pair.scene.world.finish_phase();
    assert_eq!(pair.scene.frame().renderers.len(), 1);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
}

#[test]
fn host_sibling_reorder_rebuilds_the_table() {
    let mut pair = pair();
    pair.scene.world.notify_sibling_order(pair.a).unwrap();
    pair.scene.frame();
    assert_eq!(renderer_work(&pair.scene), ["renderers"]);
}

#[test]
fn material_destruction_and_creation_rebuild_the_table() {
    let mut pair = pair();
    let other = second_material(&mut pair.scene);
    edit_renderer(&mut pair.scene.world, pair.a_renderer, |settings| {
        settings.slot_materials = vec![Some(other)];
    });
    pair.scene.frame();
    pair.scene.world.destroy_material(other).unwrap();
    let edited = pair.scene.frame();
    assert_eq!(edited.renderers[0].materials, [None]);
    assert_eq!(renderer_work(&pair.scene), ["renderers"]);
}

#[test]
fn a_changed_skin_root_is_followed_by_later_moves() {
    let mut scene = Scene::new();
    let first_bone = object(&mut scene.world);
    let second_bone = object(&mut scene.world);
    let skinned = object(&mut scene.world);
    let root = |bone| {
        Some(SkinRoot {
            bone,
            bind_pose: Mat4::IDENTITY.to_cols_array(),
        })
    };
    let handle = scene
        .world
        .add_component(
            skinned,
            ComponentDesc::MeshRenderer(MeshRenderer {
                kind: RendererKind::Skinned,
                material_count: 1,
                slot_materials: vec![Some(scene.material)],
                skin: crate::SkinBinding {
                    drawn_mesh: 7,
                    root: root(first_bone),
                },
                ..Default::default()
            }),
        )
        .unwrap();
    let peer = object(&mut scene.world);
    renderer(&mut scene.world, peer, scene.material);
    scene.frame();
    edit_renderer(&mut scene.world, handle, |settings| {
        settings.skin.root = root(second_bone);
    });
    scene.frame();
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
    move_to(&mut scene.world, second_bone, Vec3::X * 4.0);
    let moved = scene.frame();
    assert_eq!(x_of(&moved.renderers[0]), 4.0_f32.to_bits());
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
}

#[test]
fn a_skin_losing_its_root_merges_the_table() {
    let mut scene = Scene::new();
    let bone = object(&mut scene.world);
    let skinned = object(&mut scene.world);
    let handle = scene
        .world
        .add_component(
            skinned,
            ComponentDesc::MeshRenderer(MeshRenderer {
                kind: RendererKind::Skinned,
                material_count: 1,
                slot_materials: vec![Some(scene.material)],
                skin: crate::SkinBinding {
                    drawn_mesh: 7,
                    root: Some(SkinRoot {
                        bone,
                        bind_pose: Mat4::IDENTITY.to_cols_array(),
                    }),
                },
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(scene.frame().renderers.len(), 1);
    edit_renderer(&mut scene.world, handle, |settings| {
        settings.skin.root = None;
    });
    let edited = scene.frame();
    assert_eq!(edited.renderers.len(), 0);
    assert_eq!(edited.skinned_not_drawn, 1);
    assert_eq!(renderer_work(&scene), ["renderer merge"]);
}

#[cfg(feature = "ui")]
mod canvas {
    mod transforms;

    use super::*;
    use crate::ui::{CanvasRenderer, UiExtraUv, UiGeometry, UiVertex};

    fn leaf_geometry() -> std::sync::Arc<UiGeometry> {
        let vertices = [(0., 0.), (0., 1.), (1., 1.)].map(|(x, y)| UiVertex {
            position: [x, y, 0.],
            uv: [x, y],
            color: [1.; 4],
            normal: [0.; 3],
            extra_uv: UiExtraUv::default(),
        });
        std::sync::Arc::new(UiGeometry::new(vertices.into(), vec![0, 1, 2]).unwrap())
    }

    struct CanvasTable {
        pair: Pair,
        root: ObjectHandle,
        group: ComponentHandle,
        leaves: [(ObjectHandle, ComponentHandle); 2],
    }

    fn leaf(world: &mut World, root: ObjectHandle, alpha: f32) -> (ObjectHandle, ComponentHandle) {
        use crate::ui::RectTransform;
        let leaf = object(world);
        world
            .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
            .unwrap();
        world
            .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
            .unwrap();
        let handle = world.add_component(leaf, canvas_renderer(alpha)).unwrap();
        (leaf, handle)
    }

    fn canvas_renderer(alpha: f32) -> ComponentDesc {
        ComponentDesc::CanvasRenderer(CanvasRenderer {
            geometry: Some(leaf_geometry()),
            alpha,
            ..Default::default()
        })
    }

    /// Two mesh renderers and two canvas leaves under one canvas, with the table warm.
    fn canvas_table() -> CanvasTable {
        use crate::ui::{Canvas, CanvasGroup, RectTransform};

        let mut pair = pair();
        let root = object(&mut pair.scene.world);
        let world = &mut pair.scene.world;
        world
            .add_component(root, ComponentDesc::Canvas(Canvas::default()))
            .unwrap();
        world
            .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
            .unwrap();
        let group = world
            .add_component(root, ComponentDesc::CanvasGroup(CanvasGroup::default()))
            .unwrap();
        let leaves = [leaf(world, root, 1.0), leaf(world, root, 0.75)];
        assert_eq!(pair.scene.frame().renderers.len(), 4);
        CanvasTable {
            pair,
            root,
            group,
            leaves,
        }
    }

    // Old World captures world canvases with thousands of mesh renderers. Any edit to such a
    // table rebuilt it whole: 726 rebuilds in a steady RomeTurn42 window and 102 in its END YEAR
    // turn (gpujob 001564), about 56 ms each. A canvas leaf's view can depend on its whole
    // canvas, so the table re-reads every leaf instead, and patches only the dirty mesh views.
    #[test]
    fn edits_to_a_table_with_canvas_leaves_re_read_entries() {
        use crate::ui::CanvasGroup;

        let mut table = canvas_table();
        let scene = &mut table.pair.scene;
        let [(_, first), _] = table.leaves;

        // The leaf's own description.
        scene
            .world
            .set_component(first, canvas_renderer(0.5))
            .unwrap();
        scene.frame();
        assert_eq!(renderer_work(scene), ["renderer entries"]);

        // An ancestor's group, which every leaf under it reads.
        scene
            .world
            .set_component(
                table.group,
                ComponentDesc::CanvasGroup(CanvasGroup {
                    alpha: 0.25,
                    ..Default::default()
                }),
            )
            .unwrap();
        let grouped = scene.frame();
        assert_eq!(renderer_work(scene), ["renderer entries"]);
        assert_eq!(grouped.renderers.len(), 4);

        // A mesh renderer's material, next to the canvas. Creating a material is a
        // material-membership change; settle it before the edit.
        let other = second_material(scene);
        scene.frame();
        edit_renderer(&mut scene.world, table.pair.a_renderer, |settings| {
            settings.slot_materials = vec![Some(other)];
        });
        scene.frame();
        assert_eq!(renderer_work(scene), ["renderer entries"]);

        // Unrelated object churn changes a layout revision.
        object(&mut scene.world);
        scene.frame();
        assert!(!renderer_work(scene).contains(&"renderers"));

        // A move of the canvas root.
        move_to(&mut scene.world, table.root, Vec3::X);
        scene.frame();
        assert_eq!(renderer_work(scene), ["renderer entries"]);
    }

    #[test]
    fn a_moved_leaf_re_reads_the_whole_canvas_after_a_merge() {
        use super::super::super::renderers::{renderer_view_reads, reset_renderer_view_reads};

        let mut table = canvas_table();
        let scene = &mut table.pair.scene;
        let added = object(&mut scene.world);
        mesh_object(&mut scene.world, added, scene.material);
        scene.frame();
        assert_eq!(renderer_work(scene), ["renderer merge"]);
        reset_renderer_view_reads();
        move_to(&mut scene.world, table.leaves[0].0, Vec3::X);
        scene.frame();
        assert_eq!(renderer_work(scene), ["renderer entries"]);
        assert_eq!(renderer_view_reads(), 2, "both leaves and no mesh renderer");
    }

    #[test]
    fn a_group_edit_reaches_the_views_of_canvas_leaves_below_it() {
        let mut table = canvas_table();
        let handles = table.leaves.map(|(_, handle)| handle);
        let scene = &mut table.pair.scene;
        let group = scene
            .world
            .add_component(
                table.root,
                ComponentDesc::SortingGroup(crate::SortingGroup::default()),
            )
            .unwrap();
        let keys = |frame: &GraphicsSnapshot| {
            handles.map(|handle| {
                let view = frame.renderers.iter().find(|view| view.component == handle);
                view.expect("the leaf's view").sort_key.clone()
            })
        };
        let before = keys(&scene.frame());
        scene
            .world
            .set_component(
                group,
                ComponentDesc::SortingGroup(crate::SortingGroup {
                    sorting_order: 5,
                    ..Default::default()
                }),
            )
            .unwrap();
        let after = keys(&scene.frame());
        assert!(
            after
                .iter()
                .zip(&before)
                .all(|(after, before)| after > before)
        );
    }

    // Each take is checked against a fresh read, so these only need to run.
    #[test]
    fn canvas_leaf_order_and_visibility_changes_match_a_fresh_read() {
        let mut table = canvas_table();
        let scene = &mut table.pair.scene;
        let [(first, _), (second, _)] = table.leaves;

        scene.world.notify_sibling_order(second).unwrap();
        scene.frame();
        scene
            .world
            .set_parent(second, Some(table.root), ParentSpace::KeepLocal)
            .unwrap();
        scene.frame();
        scene.world.set_active(first, false).unwrap();
        assert_eq!(scene.frame().renderers.len(), 3);
        scene.world.set_active(first, true).unwrap();
        assert_eq!(scene.frame().renderers.len(), 4);
    }
}

#[test]
fn a_view_carries_its_renderers_component_in_every_take() {
    let mut pair = pair();
    let first = pair.scene.frame();
    let components: Vec<_> = first.renderers.iter().map(|view| view.component).collect();
    assert_eq!(components, [pair.a_renderer, pair.b_renderer]);

    // A patched table keeps each view's component.
    edit_renderer(&mut pair.scene.world, pair.a_renderer, |settings| {
        settings.sorting_order = 4;
    });
    let patched = pair.scene.frame();
    assert_eq!(patched.renderers[0].component, pair.a_renderer);
    assert_eq!(patched.renderers[1].component, pair.b_renderer);
    // A later take of the unchanged world gives the same renderers the same components.
    let again = pair.scene.frame();
    assert_eq!(again.renderers[0].component, pair.a_renderer);
    assert_eq!(again.renderers[1].component, pair.b_renderer);
}

#[test]
fn two_views_of_different_components_differ_even_when_all_else_matches() {
    let pair = pair();
    let mut scene = pair.scene;
    let frame = scene.frame();
    let mut other = frame.renderers[0].clone();
    other.component = frame.renderers[1].component;
    assert_ne!(other, frame.renderers[0]);
}
