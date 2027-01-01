mod global_sections;
mod light_index;
mod renderer_revisions;
mod retained_edits;
mod retained_links;
mod retained_merge;
mod shared_buffers;
mod typed_take;

use super::*;
use crate::graphics::environment::{Ambient, Reflection};
use crate::graphics::{
    ComputeKernel, MaterialEdit, PropertyValue, ShaderSource, TargetRef, TextureRef, WorldSampler,
};
use crate::presentation::Light;
use crate::{
    LocalTransform, MeshFilter, ObjectDesc, ObjectHandle, ParentSpace, PresentationChanges,
    PresentationCursor, PresentationKinds, WorldSettings,
};
use glam::Vec3;

struct Scene {
    world: World,
    camera: ComponentHandle,
    camera_object: ObjectHandle,
    light: ComponentHandle,
    light_object: ObjectHandle,
    target: RenderTextureId,
    material: MaterialId,
}

impl Scene {
    fn new() -> Self {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let camera_object = object(&mut world);
        let camera = world
            .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
            .unwrap();
        let light_object = object(&mut world);
        let light = world
            .add_component(light_object, ComponentDesc::Light(Light::default()))
            .unwrap();
        let target = texture(&mut world);
        let shader = world
            .create_shader(WorldShader {
                name: "Test".into(),
                source: None,
            })
            .unwrap();
        let material = world.create_material(shader).unwrap();
        Self {
            world,
            camera,
            camera_object,
            light,
            light_object,
            target,
            material,
        }
    }

    fn queue(&mut self) {
        self.world
            .record_offscreen(OffscreenWork::CameraRender {
                camera: self.camera,
                target: self.target,
            })
            .unwrap();
    }

    fn frame(&mut self) -> GraphicsSnapshot {
        self.queue();
        take(&mut self.world)
    }

    fn change_material(&mut self) {
        self.world
            .edit_material(
                self.material,
                MaterialEdit::Property(PropertyValue::Float("_Strength".into(), 2.0)),
            )
            .unwrap();
    }
}

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn texture(world: &mut World) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: 8,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn move_to(world: &mut World, object: ObjectHandle, translation: Vec3) {
    world
        .set_local_transform(
            object,
            LocalTransform {
                translation,
                ..Default::default()
            },
        )
        .unwrap();
}

fn renderer(world: &mut World, object: ObjectHandle, material: MaterialId) -> ComponentHandle {
    world
        .add_component(
            object,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 3,
                drawn_mesh: 3,
            }),
        )
        .unwrap();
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

// The verification path compares each take with a reconstruction from the same drained frame.
fn take(world: &mut World) -> GraphicsSnapshot {
    GraphicsSnapshot::take(world).unwrap()
}

#[test]
fn unchanged_idle_take_rebuilds_no_sections() {
    let mut scene = Scene::new();
    let object = object(&mut scene.world);
    renderer(&mut scene.world, object, scene.material);
    let first = scene.frame();
    assert_eq!(scene.frame(), first);
    assert_eq!(scene.world.graphics.snapshot_rebuilds, [] as [&str; 0]);
}

#[test]
fn no_work_idle_take_rebuilds_no_sections() {
    let mut scene = Scene::new();
    take(&mut scene.world);
    take(&mut scene.world);
    assert_eq!(scene.world.graphics.snapshot_rebuilds, [] as [&str; 0]);
}

#[test]
fn camera_motion_rebuilds_only_cameras() {
    let mut scene = Scene::new();
    let object = object(&mut scene.world);
    renderer(&mut scene.world, object, scene.material);
    scene.frame();
    move_to(&mut scene.world, scene.camera_object, Vec3::X);
    assert_eq!(
        scene.frame().cameras[&scene.camera].world_matrix[12].to_bits(),
        1.0_f32.to_bits()
    );
    assert_eq!(scene.world.graphics.snapshot_rebuilds, ["cameras"]);
}

#[test]
fn camera_settings_rebuild_only_cameras_without_invalidating_rect_layout() {
    use crate::presentation_revisions::RECT;

    let mut scene = Scene::new();
    let before = scene.frame().cameras[&scene.camera].settings;
    let rect_revision = scene.world.presentation_revisions()[RECT];
    let settings = Camera {
        culling_mask: 1,
        ..before
    };
    scene
        .world
        .set_component(scene.camera, ComponentDesc::Camera(settings))
        .unwrap();

    assert_eq!(scene.world.presentation_revisions()[RECT], rect_revision);
    assert_eq!(scene.frame().cameras[&scene.camera].settings, settings);
    assert_eq!(scene.world.graphics.snapshot_rebuilds, ["cameras"]);
}

#[test]
fn material_property_change_rebuilds_only_materials() {
    let mut scene = Scene::new();
    let object = object(&mut scene.world);
    renderer(&mut scene.world, object, scene.material);
    let buffer = scene.world.create_compute_buffer(1, 4, 0).unwrap();
    scene
        .world
        .set_material_buffer(scene.material, "_Buffer".into(), Some(buffer))
        .unwrap();
    scene.frame();
    scene.change_material();
    let edited = scene.frame();
    assert_eq!(
        edited.materials[&scene.material]
            .properties
            .float("_Strength"),
        Some(2.0)
    );
    assert_eq!(scene.world.graphics.snapshot_rebuilds, ["materials"]);
}

#[cfg(feature = "ui")]
#[test]
fn unrelated_rect_animation_keeps_idle_offscreen_sections() {
    let mut scene = Scene::new();
    let drawn = object(&mut scene.world);
    renderer(&mut scene.world, drawn, scene.material);
    let ui = object(&mut scene.world);
    let rect = scene
        .world
        .add_component(
            ui,
            ComponentDesc::RectTransform(crate::ui::RectTransform::default()),
        )
        .unwrap();
    let first = scene.frame();
    for x in [1.0, 2.0] {
        scene
            .world
            .set_component(
                rect,
                ComponentDesc::RectTransform(crate::ui::RectTransform {
                    anchored_position: glam::Vec2::new(x, 0.0),
                    ..Default::default()
                }),
            )
            .unwrap();
        assert_eq!(scene.frame(), first);
        assert!(
            scene.world.graphics.snapshot_rebuilds.is_empty(),
            "{:?}",
            scene.world.graphics.snapshot_rebuilds
        );
    }
}

#[test]
fn moving_one_captured_renderer_refreshes_only_its_view() {
    let mut scene = Scene::new();
    let stationary = object(&mut scene.world);
    renderer(&mut scene.world, stationary, scene.material);
    let moving = object(&mut scene.world);
    renderer(&mut scene.world, moving, scene.material);
    let first = scene.frame();
    move_to(&mut scene.world, moving, Vec3::X);
    let updated = scene.frame();
    assert_eq!(updated.renderers[0], first.renderers[0]);
    assert_eq!(
        updated.renderers[1].local_to_world[12].to_bits(),
        1.0_f32.to_bits()
    );
    assert_eq!(updated.renderer_sets, first.renderer_sets);
    assert!(
        !scene
            .world
            .graphics
            .snapshot_rebuilds
            .contains(&"renderers")
    );
}

#[test]
fn frame_local_material_versions_do_not_invalidate_live_materials() {
    let mut scene = Scene::new();
    let drawn = object(&mut scene.world);
    renderer(&mut scene.world, drawn, scene.material);
    let shader = scene.world.material(scene.material).unwrap().shader;
    let blit = scene.world.create_material(shader).unwrap();
    scene.frame();
    for strength in [1.0, 2.0] {
        scene
            .world
            .record_offscreen(OffscreenWork::Blit {
                source: TextureRef::Render(scene.target),
                target: TargetRef::Render(scene.target),
                material: Some(blit),
                pass: -1,
            })
            .unwrap();
        scene
            .world
            .edit_material(
                blit,
                MaterialEdit::Property(PropertyValue::Float("_Strength".into(), strength)),
            )
            .unwrap();
        let snapshot = scene.frame();
        let version = material_names(&snapshot.work).next().unwrap();
        assert_ne!(version, blit);
        assert!(snapshot.materials.contains_key(&scene.material));
        assert!(snapshot.materials.contains_key(&version));
        assert!(
            !scene
                .world
                .graphics
                .snapshot_rebuilds
                .contains(&"materials")
        );
    }
}

/// Where a snapshot holds a material. Comparing addresses across two held snapshots shows whether
/// a take copied the material or shared the one the previous take held.
fn held_at(snapshot: &GraphicsSnapshot, id: MaterialId) -> *const WorldMaterial {
    use std::borrow::Borrow;
    let held: &WorldMaterial = snapshot
        .materials
        .get(&id)
        .expect("material in snapshot")
        .borrow();
    held
}

// Old World records material versions in most frames. Adding a frame's versions to a snapshot
// copied every material the frame draws with, properties and all, on every take; the copy was
// dropped a frame later. A take must share unchanged materials with the previous take, which the
// caller still holds, and still carry the frame's own versions.
#[test]
fn frame_material_versions_share_unchanged_materials_between_takes() {
    let mut scene = Scene::new();
    let drawn = object(&mut scene.world);
    renderer(&mut scene.world, drawn, scene.material);
    let shader = scene.world.material(scene.material).unwrap().shader;
    let blit = scene.world.create_material(shader).unwrap();
    let mut held = Vec::new();
    for strength in [1.0, 2.0, 3.0] {
        scene
            .world
            .record_offscreen(OffscreenWork::Blit {
                source: TextureRef::Render(scene.target),
                target: TargetRef::Render(scene.target),
                material: Some(blit),
                pass: -1,
            })
            .unwrap();
        scene
            .world
            .edit_material(
                blit,
                MaterialEdit::Property(PropertyValue::Float("_Strength".into(), strength)),
            )
            .unwrap();
        let snapshot = scene.frame();
        let version = material_names(&snapshot.work).next().unwrap();
        assert!(snapshot.materials.contains_key(&version));
        held.push(snapshot);
    }
    let first = held_at(&held[1], scene.material);
    assert!(
        std::ptr::eq(first, held_at(&held[2], scene.material)),
        "an unchanged material was copied into each take"
    );
    scene.change_material();
    let changed = scene.frame();
    assert_eq!(
        *changed.materials[&scene.material],
        *scene.world.material(scene.material).unwrap(),
        "a changed material is read again"
    );
    assert!(!std::ptr::eq(first, held_at(&changed, scene.material)));
}

#[test]
fn scripted_scene_matches_fresh_after_each_change() {
    let mut scene = Scene::new();
    scene.frame();
    edit_cameras_and_lights(&mut scene);
    edit_renderers_and_materials(&mut scene);
    edit_textures_and_environment(&mut scene);
    dispatch_and_drain(&mut scene);
    force_resync(&mut scene);
}

fn edit_cameras_and_lights(scene: &mut Scene) {
    let parent = object(&mut scene.world);
    scene
        .world
        .set_parent(scene.camera_object, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(scene.light_object, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    scene.frame();
    move_to(&mut scene.world, parent, Vec3::Y);
    scene.frame();
    scene
        .world
        .set_component(
            scene.camera,
            ComponentDesc::Camera(Camera {
                culling_mask: 1,
                ..Default::default()
            }),
        )
        .unwrap();
    scene.frame();
    let buffers = CameraBuffers::new(&[scene.target], None).unwrap();
    scene
        .world
        .set_camera_buffers(scene.camera, Some(buffers))
        .unwrap();
    scene.frame();
    scene.world.set_camera_buffers(scene.camera, None).unwrap();
    scene.frame();
    edit_lights(scene);
}

fn edit_lights(scene: &mut Scene) {
    scene
        .world
        .set_component(
            scene.light,
            ComponentDesc::Light(Light {
                enabled: false,
                ..Default::default()
            }),
        )
        .unwrap();
    scene.frame();
    scene
        .world
        .set_component(
            scene.light,
            ComponentDesc::Light(Light {
                enabled: true,
                ..Default::default()
            }),
        )
        .unwrap();
    scene.frame();
    scene
        .world
        .set_component(
            scene.light,
            ComponentDesc::Light(Light {
                enabled: true,
                settings: LightSettings {
                    intensity: 3.0,
                    ..Default::default()
                },
            }),
        )
        .unwrap();
    scene.frame();
    move_to(&mut scene.world, scene.light_object, Vec3::Z);
    scene.frame();
}

fn edit_renderers_and_materials(scene: &mut Scene) {
    let drawn = object(&mut scene.world);
    let handle = renderer(&mut scene.world, drawn, scene.material);
    scene.frame();
    scene.queue();
    scene.world.set_active(drawn, false).unwrap();
    scene.queue();
    let taken = take(&mut scene.world);
    assert_eq!(taken.record_renderers(0), Some([0].as_slice()));
    assert_eq!(taken.record_renderers(1), Some([].as_slice()));
    scene.world.set_active(drawn, true).unwrap();
    scene
        .world
        .set_component(handle, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap();
    scene.frame();
    scene
        .world
        .set_component(
            handle,
            ComponentDesc::MeshRenderer(MeshRenderer {
                material_count: 1,
                slot_materials: vec![Some(scene.material)],
                ..Default::default()
            }),
        )
        .unwrap();
    scene.frame();
    scene.change_material();
    scene.frame();
    scene
        .world
        .set_global_property(PropertyValue::Float("_Global".into(), 1.0))
        .unwrap();
    scene.frame();
    scene.world.clear_global_properties();
    scene.frame();
    scene.world.destroy_object(drawn).unwrap();
    scene.frame();
    let replacement = object(&mut scene.world);
    assert_ne!(drawn, replacement);
    assert_eq!(drawn.0.slot, replacement.0.slot);
    renderer(&mut scene.world, replacement, scene.material);
    scene.frame();
}

fn edit_textures_and_environment(scene: &mut Scene) {
    let texture_id = texture(&mut scene.world);
    scene.frame();
    let current = *scene.world.render_texture(texture_id).unwrap();
    scene
        .world
        .update_render_texture(
            texture_id,
            WorldRenderTexture {
                width: 16,
                ..current
            },
        )
        .unwrap();
    scene.frame();
    scene
        .world
        .set_environment(Environment {
            ambient: Some(Ambient::default()),
            reflection: Some(Reflection {
                custom: TextureRef::Render(texture_id),
                ..Default::default()
            }),
        })
        .unwrap();
    scene.frame();
    scene
        .world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Render(texture_id),
            target: TargetRef::Render(scene.target),
            material: None,
            pass: -1,
        })
        .unwrap();
    scene.world.destroy_render_texture(texture_id).unwrap();
    assert!(scene.frame().render_textures.contains_key(&texture_id));
    assert!(!scene.frame().render_textures.contains_key(&texture_id));
    let replacement = texture(&mut scene.world);
    assert_ne!(replacement, texture_id);
    assert!(scene.frame().render_textures.contains_key(&replacement));
}

fn dispatch_and_drain(scene: &mut Scene) {
    let shader = scene
        .world
        .create_compute_shader(WorldComputeShader {
            name: "Compute".into(),
            source: ShaderSource {
                file: "test.assets".into(),
                path_id: 1,
            },
            kernels: vec![ComputeKernel {
                name: "Main".into(),
                thread_group_size: Some([1, 1, 1]),
            }],
            generation: 0,
        })
        .unwrap();
    let buffer = scene.world.create_compute_buffer(1, 4, 0).unwrap();
    scene
        .world
        .bind_compute_buffer(shader, 0, "_Output".into(), buffer)
        .unwrap();
    for byte in [1, 2] {
        scene
            .world
            .set_compute_buffer_data(buffer, 0, &[byte; 4])
            .unwrap();
        scene.world.dispatch_compute(shader, 0, [1, 1, 1]).unwrap();
        let snapshot = scene.frame();
        assert_eq!(snapshot.compute_buffers[&buffer].contents[..], [byte; 4]);
        assert_eq!(
            snapshot.record_renderers(snapshot.work.len() - 1),
            Some([0].as_slice())
        );
    }
    let drained = take(&mut scene.world);
    assert!(
        drained.work.is_empty()
            && drained.record_sets.is_empty()
            && drained.compute_buffers.is_empty()
    );
}

fn force_resync(scene: &mut Scene) {
    scene.frame();
    let PresentationChanges::Changes { cursor, .. } = scene
        .world
        .changes_since(PresentationCursor::default(), PresentationKinds::ALL)
    else {
        panic!("fixture exceeded history before resync step");
    };
    for i in 0_u16..4200 {
        move_to(
            &mut scene.world,
            scene.camera_object,
            Vec3::X * f32::from(i),
        );
    }
    assert!(matches!(
        scene.world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::FullResync { .. }
    ));
    assert_eq!(
        scene.frame().cameras[&scene.camera].world_matrix[12].to_bits(),
        4199.0_f32.to_bits()
    );
}
