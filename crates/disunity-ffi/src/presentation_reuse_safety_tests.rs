//! Reusing a prepared frame is safe across FFI writes: after one write through its export, a
//! prepare from the previous token returns exactly what a fresh prepare of the same world
//! returns, and it reuses the stored frame only for writes that leave the picture alone.
use super::ui_reuse_tests::{
    Exported, base_request, fixture, full_extractions, prepare_from_base, read_rows, set_text,
    test_font,
};
use super::{DisunityPresentation, prepare_with_mesh_reuse};
use crate::{
    camera::{DisunityCamera, disunity_camera_read, disunity_camera_target_buffers_write},
    camera_layers::disunity_light2d_write,
    graphics::disunity_material_destroy,
    graphics_properties::{
        DisunityTextureSlot, disunity_shader_float_write, disunity_shader_texture_write,
        disunity_shader_vector_write,
    },
    hierarchy::{disunity_gameobject_set_active, disunity_transform_parent},
    light::{DisunityLight, disunity_light_read, disunity_light_write},
    object_api::{
        DisunityTransform, disunity_component_destroy, disunity_object_text_write,
        disunity_transform_write,
    },
    scheduling::DisunityAdvance,
    sprites::{DisunitySprite, disunity_sprite_read, disunity_sprite_write},
    text_style::{DisunityTextStyle, disunity_text_style_read, disunity_text_style_write},
    textures::{DisunityTextureInfo, FIRST_PLAYER_TEXTURE, disunity_texture_store},
    ui::disunity_font_register,
};
use std::sync::Arc;
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, LocalTransform, MeshFilter, MeshRenderer, ObjectDesc,
    ObjectHandle, World,
    graphics::{MaterialId, WorldRenderTexture, WorldSampler, WorldShader},
    presentation::{
        Camera, GlobalLight2d, Light, Sprite, SpriteLighting, SpriteRenderer,
        light_views::LightView, mesh_objects::MeshObject,
    },
};

/// Fails unless the frame stored for a reused prepare equals a fresh extraction of the live
/// world: the header, the plan with its UI, the mesh objects, the lights and the shadow switch.
/// The prepare is an `extern "C"` call, so a mismatch is an error the test reads from the ABI
/// rather than a panic, which would abort the whole test process.
pub(super) fn verify_matches_fresh_extraction(
    session: &mut crate::store::Session,
    request: &super::DisunityPrepareFromBase,
    header: &super::DisunityPresentation,
) -> Result<(), crate::errors::AbiError> {
    use worldrunner_world_simulation::presentation::frame::{PresentationFrame, extract_frame};
    let size = [request.viewport_width, request.viewport_height];
    let PresentationFrame {
        mut plan,
        ui,
        mesh_objects,
        lights,
        render_shadows,
    } = extract_frame(&mut session.native, &session.fonts, size)?;
    super::compose_ui(&mut plan, &ui, request.glyph_floor)?;
    let fresh = super::presentation_header(&plan, mesh_objects.len(), size)?;
    agree("header", &format!("{header:?}"), &format!("{fresh:?}"))?;
    agree("plan", &session.presentation.as_ref(), &Some(&plan))?;
    agree("mesh objects", &session.mesh_objects, &mesh_objects)?;
    agree("lights", &session.lights, &lights)?;
    agree("shadow switch", &session.render_shadows, &render_shadows)
}

fn agree<T: PartialEq + std::fmt::Debug>(
    what: &str,
    stored: &T,
    fresh: &T,
) -> Result<(), crate::errors::AbiError> {
    if stored == fresh {
        return Ok(());
    }
    Err(format!("the reused {what} is stale: stored {stored:?}, fresh {fresh:?}").into())
}

const MESH: u64 = (1 << 41) + 2;

/// What a prepared frame shows: the exported rows, its mesh objects, lights and shadow switch.
#[derive(Debug, PartialEq)]
struct Observed {
    rows: Exported,
    meshes: Vec<MeshObject>,
    lights: Vec<LightView>,
    shadows: Option<bool>,
}

/// The fixture world of the UI reuse tests plus the objects the FFI writes below act on, each
/// known to the ABI by an identity.
struct Scene {
    world: u64,
    camera: u64,
    sprite_object: u64,
    sprite: u64,
    light: u64,
    global_light: u64,
    material: u64,
    target: u64,
    text: u64,
    mover: u64,
}

fn expose_object(world: u64, object: ObjectHandle) -> u64 {
    let mut store = crate::lock_store();
    let id = store.allocate_handle().unwrap();
    store.session_mut(world).unwrap().objects.insert(id, object);
    id
}

fn expose_component(world: u64, component: ComponentHandle) -> u64 {
    let mut store = crate::lock_store();
    let id = store.allocate_handle().unwrap();
    let session = store.session_mut(world).unwrap();
    session.dispatch.components.insert(id, component);
    id
}

/// The first published component `pick` accepts, with its owner.
fn find(world: u64, pick: impl Fn(&ComponentDesc) -> bool) -> (ComponentHandle, ObjectHandle) {
    let store = crate::lock_store();
    let native = &store.session(world).unwrap().native;
    native
        .published_components()
        .find(|component| pick(&component.desc))
        .map(|component| (component.handle, component.object))
        .expect("the fixture holds this component")
}

fn render_texture() -> WorldRenderTexture {
    WorldRenderTexture {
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
    }
}

fn lit_sprite_renderer() -> SpriteRenderer {
    SpriteRenderer {
        sprite: Some(
            Sprite {
                identity: 0,
                texture: 21,
                rect: [0., 0., 2., 2.],
                pivot: [0.5, 0.5],
                pixels_per_unit: 1.,
                texture_size: [2, 2],
                placement: worldrunner_world_simulation::presentation::SpritePlacement::FullRect,
            }
            .register()
            .unwrap(),
        ),
        lighting: SpriteLighting::Global,
        ..Default::default()
    }
}

/// Raises the fixture camera above a spare one and gives the text something to draw.
fn arrange_cameras_and_text(native: &mut World, camera: ComponentHandle, text: ComponentHandle) {
    let ComponentDesc::Camera(front) = native.component(camera).unwrap().desc.clone() else {
        unreachable!("the fixture's camera");
    };
    native
        .set_component(camera, ComponentDesc::Camera(Camera { depth: 5, ..front }))
        .unwrap();
    let ComponentDesc::Text(mut run) = native.component(text).unwrap().desc.clone() else {
        unreachable!("the fixture's text");
    };
    run.text = "AB".into();
    native
        .set_component(text, ComponentDesc::Text(run))
        .unwrap();
    let spare = native.create_object(ObjectDesc::default()).unwrap();
    let behind = Camera {
        depth: -5,
        background: [0.5, 0.5, 0.5, 1.],
        ..Default::default()
    };
    native
        .add_component(spare, ComponentDesc::Camera(behind))
        .unwrap();
}

/// A lit sprite, a global light that dims it, and a point light; returns the two lights.
fn add_lights(native: &mut World) -> (ComponentHandle, ComponentHandle) {
    let lit = native.create_object(ObjectDesc::default()).unwrap();
    native
        .add_component(lit, ComponentDesc::Sprite(lit_sprite_renderer()))
        .unwrap();
    let lamp = native.create_object(ObjectDesc::default()).unwrap();
    let dim = GlobalLight2d {
        intensity: 0.5,
        ..Default::default()
    };
    let global = native
        .add_component(lamp, ComponentDesc::GlobalLight2d(dim))
        .unwrap();
    let bulb = native.create_object(ObjectDesc::default()).unwrap();
    let point = native
        .add_component(bulb, ComponentDesc::Light(Light::default()))
        .unwrap();
    (point, global)
}

/// A mesh renderer with one slot drawing a new material.
fn add_mesh(native: &mut World) -> MaterialId {
    let shader = native
        .create_shader(WorldShader {
            name: "Test".into(),
            source: None,
        })
        .unwrap();
    let material = native.create_material(shader).unwrap();
    let mesh = native.create_object(ObjectDesc::default()).unwrap();
    let filter = MeshFilter {
        mesh: 4,
        drawn_mesh: MESH,
    };
    let renderer = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        ..Default::default()
    };
    for desc in [
        ComponentDesc::MeshFilter(filter),
        ComponentDesc::MeshRenderer(renderer),
    ] {
        native.add_component(mesh, desc).unwrap();
    }
    material
}

/// Adds objects and components to the UI fixture natively and gives each an ABI identity.
fn scene() -> Scene {
    let world = fixture();
    let (camera, _) = find(world, |desc| matches!(desc, ComponentDesc::Camera(_)));
    let (sprite, sprite_object) = find(world, |desc| matches!(desc, ComponentDesc::Sprite(_)));
    let (text, _) = find(world, |desc| matches!(desc, ComponentDesc::Text(_)));
    let (light, global_light, material, target, mover) = {
        let mut store = crate::lock_store();
        let native = &mut store.session_mut(world).unwrap().native;
        arrange_cameras_and_text(native, camera, text);
        let (light, global_light) = add_lights(native);
        let material = add_mesh(native);
        let target = native.create_render_texture(render_texture()).unwrap();
        let moved = LocalTransform {
            translation: glam::Vec3::new(2., 0., 0.),
            ..Default::default()
        };
        let mover = native
            .create_object(ObjectDesc {
                local_transform: moved,
                ..Default::default()
            })
            .unwrap();
        (light, global_light, material, target, mover)
    };
    let scene = Scene {
        world,
        camera: expose_component(world, camera),
        sprite_object: expose_object(world, sprite_object),
        sprite: expose_component(world, sprite),
        light: expose_component(world, light),
        global_light: expose_component(world, global_light),
        material: material.to_bits(),
        target: target.to_bits(),
        text: expose_component(world, text),
        mover: expose_object(world, mover),
    };
    set_color(&scene, [0.2, 0.4, 0.6, 0.8]);
    scene
}

fn set_color(scene: &Scene, value: [f32; 4]) {
    let result = unsafe {
        disunity_shader_vector_write(
            scene.world,
            0,
            scene.material,
            b"_Color".as_ptr(),
            6,
            value.as_ptr(),
        )
    };
    assert_eq!(result.code, 0);
}

fn observe(world: u64) -> Observed {
    let rows = read_rows(world);
    let store = crate::lock_store();
    let session = store.session(world).unwrap();
    Observed {
        rows,
        meshes: session
            .mesh_objects
            .iter()
            .map(|mesh| (**mesh).clone())
            .collect(),
        lights: session.lights.clone(),
        shadows: session.render_shadows,
    }
}

/// What the write does to the prepare that follows it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reuse {
    /// The picture stays, and the stored frame is returned as it is.
    Same,
    /// Only the UI changes, and only the UI is rebuilt.
    UiOnly,
    /// The picture changes and the frame is extracted again.
    Full,
}

/// Prepares, applies `write`, prepares from the returned token and compares with a fresh prepare.
fn check(name: &str, expect: Reuse, write: impl FnOnce(&Scene)) {
    let scene = scene();
    let world = scene.world;
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let (base_token, base) = (request.token, observe(world));
    write(&scene);
    let extractions = full_extractions(world);
    prepare_from_base(world, &mut request);
    let (status, token, reused) = (request.status, request.token, observe(world));
    let extracted = full_extractions(world) - extractions;

    let mut fresh = base_request();
    prepare_from_base(world, &mut fresh);
    assert_eq!(
        reused,
        observe(world),
        "{name}: the prepared frame is stale"
    );
    match expect {
        Reuse::Same => {
            assert_eq!((status, token, extracted), (1, base_token, 0), "{name}");
            assert_eq!(reused, base, "{name}: nothing in the picture changed");
        }
        Reuse::UiOnly => {
            assert_eq!(
                (status, extracted),
                (2, 0),
                "{name}: only the UI is rebuilt"
            );
            assert_ne!(reused, base, "{name}: the write changes the picture");
        }
        Reuse::Full => {
            assert_ne!(status, 1, "{name}: the stored frame is not returned");
            assert_ne!(reused, base, "{name}: the write changes the picture");
        }
    }
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

fn advance_out() -> DisunityAdvance {
    DisunityAdvance::default()
}

#[test]
fn a_transform_write_changes_the_frame() {
    check("transform", Reuse::Full, |scene| {
        let value = DisunityTransform {
            x: 1.5,
            qw: 1.,
            sx: 1.,
            sy: 1.,
            sz: 1.,
            ..Default::default()
        };
        let result = unsafe { disunity_transform_write(scene.world, scene.sprite_object, &value) };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_sprite_write_changes_the_frame() {
    check("sprite", Reuse::Full, |scene| {
        let mut value = DisunitySprite::default();
        assert_eq!(
            unsafe { disunity_sprite_read(scene.world, scene.sprite, &mut value) }.code,
            0
        );
        value.r = 0.9;
        assert_eq!(
            unsafe { disunity_sprite_write(scene.world, scene.sprite, &value) }.code,
            0
        );
    });
}

#[test]
fn a_camera_write_changes_the_frame() {
    check("camera", Reuse::Full, |scene| {
        let mut value: DisunityCamera = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { disunity_camera_read(scene.world, scene.camera, &mut value) }.code,
            0
        );
        value.r = 0.9;
        let result =
            unsafe { crate::camera::disunity_camera_write(scene.world, scene.camera, &value) };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_light_write_changes_the_frame() {
    check("light", Reuse::Full, |scene| {
        let mut value = DisunityLight::default();
        assert_eq!(
            unsafe { disunity_light_read(scene.world, scene.light, &mut value) }.code,
            0
        );
        value.intensity += 1.;
        assert_eq!(
            unsafe { disunity_light_write(scene.world, scene.light, &value) }.code,
            0
        );
    });
}

#[test]
fn a_global_light_write_changes_the_frame() {
    check("global light", Reuse::Full, |scene| {
        assert_eq!(
            disunity_light2d_write(scene.world, scene.global_light, 4, 0.25).code,
            0
        );
    });
}

#[test]
fn destroying_a_global_light_changes_the_frame_before_its_retirement() {
    check("global light destroyed", Reuse::Full, |scene| {
        assert_eq!(
            disunity_component_destroy(scene.world, scene.global_light).code,
            0
        );
    });
}

#[test]
fn a_material_colour_edit_changes_the_frame() {
    check("material colour", Reuse::Full, |scene| {
        set_color(scene, [0.9, 0.8, 0.7, 0.6]);
    });
}

const MATERIAL_TEXTURE: u64 = FIRST_PLAYER_TEXTURE + 9;

fn set_material_texture(scene: &Scene) {
    let slot = DisunityTextureSlot {
        kind: 1,
        texture: MATERIAL_TEXTURE,
        scale_x: 1.,
        scale_y: 1.,
        ..Default::default()
    };
    let result = unsafe {
        disunity_shader_texture_write(
            scene.world,
            0,
            scene.material,
            b"_MainTex".as_ptr(),
            8,
            &slot,
        )
    };
    assert_eq!(result.code, 0);
}

#[test]
fn a_material_texture_edit_changes_the_frame() {
    check("material texture", Reuse::Full, set_material_texture);
}

#[test]
fn mesh_reuse_distinguishes_ui_only_from_full_extraction() {
    let scene = scene();
    let world = scene.world;
    let mut request = base_request();
    let mut header = DisunityPresentation::default();
    let mut prepare = |request: &mut super::DisunityPrepareFromBase| {
        let reused = prepare_with_mesh_reuse(world, request, &mut header)
            .map_err(|error| error.code)
            .unwrap();
        (request.status, reused)
    };

    assert_eq!(prepare(&mut request), (0, false));
    let initial = observe(world);

    set_text(world, "A");
    assert_eq!(prepare(&mut request), (2, true));
    let ui_only = observe(world);
    assert_ne!(ui_only.rows, initial.rows);
    assert_eq!(ui_only.meshes, initial.meshes);

    let prior_token = request.token;
    set_material_texture(&scene);
    // The text edit supplies a feed row even if the material edit is unfed.
    set_text(world, "BA");
    assert_eq!(prepare(&mut request), (2, false));
    let changed = observe(world);
    assert_ne!(ui_only.meshes[0].slots[0].texture, MATERIAL_TEXTURE);
    assert_eq!(changed.meshes[0].slots[0].texture, MATERIAL_TEXTURE);

    set_text(world, "B");
    request.token = prior_token;
    assert_eq!(prepare(&mut request), (0, false));
    assert_eq!(observe(world).meshes[0].slots[0].texture, MATERIAL_TEXTURE);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

fn held_meshes(world: u64) -> Vec<Arc<MeshObject>> {
    crate::lock_store()
        .session(world)
        .unwrap()
        .mesh_objects
        .clone()
}

fn mesh_for_material(meshes: &[Arc<MeshObject>], material: u64) -> usize {
    meshes
        .iter()
        .position(|mesh| mesh.materials[0].is_some_and(|id| id.to_bits() == material))
        .expect("the prepared frame contains this material")
}

#[test]
fn a_material_only_reprepare_replaces_only_its_mesh_owner() {
    let scene = scene();
    let world = scene.world;
    let second_material = {
        let mut store = crate::lock_store();
        add_mesh(&mut store.session_mut(world).unwrap().native).to_bits()
    };
    let mut request = base_request();
    let initial_header = prepare_from_base(world, &mut request);
    assert_eq!(request.status, 0, "the fixture starts with a full prepare");
    assert_eq!(initial_header.mesh_objects, 2);

    let old_meshes = held_meshes(world);
    assert_eq!(old_meshes.len(), 2);
    let changed_index = mesh_for_material(&old_meshes, scene.material);
    let unaffected_index = mesh_for_material(&old_meshes, second_material);
    let old_changed = &old_meshes[changed_index];
    let old_unaffected = &old_meshes[unaffected_index];
    let initial = super::prepared_mesh_objects(world, initial_header.mesh_objects).unwrap();
    let accepted_token = request.token;

    set_color(&scene, [0.9, 0.8, 0.7, 0.6]);
    let changed_header = prepare_from_base(world, &mut request);
    assert_ne!(
        request.status, 1,
        "a material edit refuses whole-host reuse"
    );
    assert_ne!(request.token, accepted_token);
    assert_eq!(changed_header.mesh_objects, 2);

    let changed_meshes = held_meshes(world);
    let changed = &changed_meshes[changed_index];
    assert_eq!(changed.slots[0].color, [0.9, 0.8, 0.7, 0.6]);
    assert_eq!(
        old_changed.slots[0].color,
        [0.2, 0.4, 0.6, 0.8],
        "the previous prepared frame remains immutable"
    );
    assert!(
        !Arc::ptr_eq(old_changed, changed),
        "the edited mesh is replaced"
    );

    let presented = super::prepared_mesh_objects(world, changed_header.mesh_objects).unwrap();
    assert_eq!(
        presented[changed_index].slots[0].color,
        [0.9, 0.8, 0.7, 0.6]
    );

    assert_eq!(presented[unaffected_index], initial[unaffected_index]);
    check_stable_prepare(world, &mut request, &presented, changed);
    assert!(
        Arc::ptr_eq(&changed_meshes[unaffected_index], old_unaffected),
        "the unaffected mesh owner is shared across the material-only reprepare"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

fn check_stable_prepare(
    world: u64,
    request: &mut super::DisunityPrepareFromBase,
    presented: &[super::MeshObjectView],
    changed: &Arc<MeshObject>,
) {
    let stable_token = request.token;
    let stable_header = prepare_from_base(world, request);
    assert_eq!(
        request.status, 1,
        "the unchanged next prepare reuses safely"
    );
    assert_eq!(request.token, stable_token);
    assert_eq!(stable_header.mesh_objects, 2);
    assert_eq!(
        super::prepared_mesh_objects(world, stable_header.mesh_objects).unwrap(),
        presented
    );
    assert!(
        held_meshes(world)
            .iter()
            .any(|entry| Arc::ptr_eq(entry, changed))
    );
}

#[test]
fn destroying_a_material_changes_the_frame() {
    check("material destroyed", Reuse::Full, |scene| {
        assert_eq!(
            disunity_material_destroy(scene.world, scene.material).code,
            0
        );
    });
}

#[test]
fn giving_the_presented_camera_buffers_changes_the_frame() {
    check("camera buffers", Reuse::Full, |scene| {
        let colors = [scene.target];
        let result = unsafe {
            disunity_camera_target_buffers_write(scene.world, scene.camera, colors.as_ptr(), 1, 0)
        };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn deactivating_an_object_changes_the_frame() {
    check("set_active", Reuse::Full, |scene| {
        let mut out = advance_out();
        let result = unsafe {
            disunity_gameobject_set_active(scene.world, scene.sprite_object, 0, &mut out)
        };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn reparenting_an_object_changes_the_frame() {
    check("set_parent", Reuse::Full, |scene| {
        let mut out = advance_out();
        let result = unsafe {
            disunity_transform_parent(scene.world, scene.sprite_object, scene.mover, 0, &mut out)
        };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_text_write_rebuilds_only_the_ui() {
    check("text", Reuse::UiOnly, |scene| {
        let text = b"AB";
        let result = unsafe {
            crate::ui::disunity_text_write(scene.world, scene.text, 12., text.as_ptr(), 2)
        };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_text_colour_write_rebuilds_only_the_ui() {
    check("text colour", Reuse::UiOnly, |scene| {
        let mut value = DisunityTextStyle::default();
        assert_eq!(
            unsafe { disunity_text_style_read(scene.world, scene.text, &mut value) }.code,
            0
        );
        value.r = 0.1;
        assert_eq!(
            unsafe { disunity_text_style_write(scene.world, scene.text, &value) }.code,
            0
        );
    });
}

#[test]
fn name_and_tag_text_leave_the_frame_alone() {
    for (field, text) in [(0, "renamed"), (1, "Player")] {
        check("object text", Reuse::Same, |scene| {
            let result = unsafe {
                disunity_object_text_write(
                    scene.world,
                    scene.sprite_object,
                    field,
                    text.as_ptr(),
                    7,
                )
            };
            assert_eq!(result.code, 0);
        });
    }
}

#[test]
fn an_asset_liveness_query_leaves_the_frame_alone() {
    check("asset_alive", Reuse::Same, |scene| {
        let mut alive = 0;
        let result = unsafe { crate::assets::disunity_asset_alive(scene.world, 71, &mut alive) };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn an_input_push_leaves_the_frame_alone() {
    check("input", Reuse::Same, |scene| {
        assert_eq!(
            crate::input::disunity_input_push(scene.world, 1, 60, 0, 30, 1.).code,
            0
        );
    });
}

#[test]
fn a_texture_upload_leaves_the_frame_alone() {
    check("texture upload", Reuse::Same, |scene| {
        let info = DisunityTextureInfo {
            identity: FIRST_PLAYER_TEXTURE + 7,
            format: 4,
            width: 2,
            height: 1,
            mips: 1,
            linear: 1,
            length: 8,
            dimension: 2,
            ..Default::default()
        };
        let bytes = [1_u8; 8];
        let result =
            unsafe { disunity_texture_store(scene.world, info.identity, &info, bytes.as_ptr(), 8) };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_font_registration_leaves_the_frame_alone() {
    check("font", Reuse::Same, |scene| {
        let bytes = test_font::font();
        let mut id = 0;
        let length = u32::try_from(bytes.len()).unwrap();
        let result =
            unsafe { disunity_font_register(scene.world, bytes.as_ptr(), length, &mut id) };
        assert_eq!(result.code, 0);
    });
}

#[test]
fn a_global_shader_value_leaves_the_frame_alone() {
    check("global property", Reuse::Same, |scene| {
        let result =
            unsafe { disunity_shader_float_write(scene.world, 1, 0, b"_Global".as_ptr(), 7, 2.) };
        assert_eq!(result.code, 0);
    });
}

/// A world with a script that runs a callback when time advances, built as the callback tests do.
fn scripted_world() -> u64 {
    let scene = scene();
    let mut script = 0;
    let object = scene.sprite_object;
    unsafe {
        assert_eq!(
            crate::scheduling::disunity_script_register(scene.world, object, 42, &mut script).code,
            0
        );
        let mut work = advance_out();
        assert_eq!(
            crate::scheduling::disunity_object_wake(scene.world, object, &mut work).code,
            0
        );
        drain(scene.world, work);
    }
    scene.world
}

fn drain(world: u64, mut work: DisunityAdvance) {
    while work.kind == 1 {
        let result = unsafe {
            crate::scheduling::disunity_world_resume(
                world,
                work.ticket,
                0,
                std::ptr::null(),
                0,
                &mut work,
            )
        };
        assert_eq!(result.code, 0);
    }
}

#[test]
fn a_callback_in_flight_never_reuses_the_frame_and_its_stamp_is_not_reused_after() {
    let world = scripted_world();
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let mut work = advance_out();
    assert_eq!(
        unsafe { crate::scheduling::disunity_world_advance(world, 1, 60, &mut work) }.code,
        0
    );
    assert_eq!(work.kind, 1, "the script's callback is in flight");
    prepare_from_base(world, &mut request);
    assert_ne!(request.status, 1, "a callback is in flight");
    let during = observe(world);
    let mut fresh = base_request();
    prepare_from_base(world, &mut fresh);
    assert_eq!(during, observe(world));

    drain(world, work);
    prepare_from_base(world, &mut request);
    assert_ne!(request.status, 1, "the stamp was taken mid-callback");
    prepare_from_base(world, &mut request);
    assert_eq!(request.status, 1, "a stamp taken at rest is reused");
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}
