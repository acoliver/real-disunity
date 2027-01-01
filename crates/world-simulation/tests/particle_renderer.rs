//! A particle renderer draws the mesh it names itself, with its first material slot, and casts
//! shadows from it. One that names no mesh, or does not show, lists nothing.
use worldrunner_world_simulation::presentation::{Camera, mesh_objects::extract_mesh_objects};
use worldrunner_world_simulation::shadows::{CasterSource, LocalBounds};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, MeshRenderer, ObjectDesc, ObjectHandle, RendererKind,
    SkinBinding, SkinRoot, World, WorldSettings,
};

const MESH: u64 = (1 << 41) + 9;

fn particles(change: impl FnOnce(&mut MeshRenderer)) -> MeshRenderer {
    let mut renderer = MeshRenderer::of_kind(RendererKind::Particle);
    renderer.material_count = 1;
    renderer.skin = SkinBinding {
        drawn_mesh: MESH,
        root: None,
    };
    change(&mut renderer);
    renderer
}

fn world_with(renderer: MeshRenderer) -> (World, ObjectHandle, ComponentHandle) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let handle = world
        .add_component(object, ComponentDesc::MeshRenderer(renderer))
        .expect("a particle renderer holds a mesh of its own");
    (world, object, handle)
}

fn listed(world: &World) -> usize {
    extract_mesh_objects(world).unwrap().len()
}

#[test]
fn a_particle_renderer_with_a_mesh_is_listed_once_with_its_material() {
    let (world, object, _) = world_with(particles(|_| {}));
    let objects = extract_mesh_objects(&world).unwrap();
    assert_eq!(objects.len(), 1, "one entry for the renderer");
    assert_eq!((objects[0].object, objects[0].mesh), (object, MESH));
    assert_eq!(objects[0].slots.len(), 1, "one slot for its one material");
}

#[test]
fn a_cloned_particle_renderer_does_not_keep_the_source_mesh() {
    let (mut world, source, _) = world_with(particles(|_| {}));
    world.instantiate(source, None).unwrap();
    assert_eq!(listed(&world), 1, "only the source has a particle mesh");
}

#[test]
fn a_cloned_skinned_renderer_keeps_its_drawn_mesh() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let source = world.create_object(ObjectDesc::default()).unwrap();
    let mut renderer = MeshRenderer::of_kind(RendererKind::Skinned);
    renderer.material_count = 1;
    renderer.skin = SkinBinding {
        drawn_mesh: MESH,
        root: Some(SkinRoot {
            bone: source,
            bind_pose: [1.0; 16],
        }),
    };
    world
        .add_component(source, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
    world.instantiate(source, None).unwrap();
    assert_eq!(listed(&world), 2, "both skinned renderers share the mesh");
}

#[test]
fn a_second_material_slot_does_not_draw_the_particles_again() {
    let (world, _, _) = world_with(particles(|renderer| renderer.material_count = 2));
    let objects = extract_mesh_objects(&world).unwrap();
    assert_eq!(objects.len(), 1, "one entry for the renderer");
    assert_eq!(objects[0].slots.len(), 1, "only the first slot draws");
    assert_eq!(objects[0].materials.len(), 1, "only the first material");
}

#[test]
fn a_particle_renderer_without_a_mesh_lists_nothing() {
    let (world, _, _) = world_with(particles(|renderer| renderer.skin = SkinBinding::default()));
    assert_eq!(listed(&world), 0);
}

#[test]
fn a_disabled_or_forced_off_particle_renderer_lists_nothing() {
    for change in [
        (|r| r.switches.enabled = false) as fn(&mut MeshRenderer),
        |r| r.switches.force_rendering_off = true,
    ] {
        let (world, _, _) = world_with(particles(change));
        assert_eq!(listed(&world), 0);
    }
}

#[test]
fn a_particle_renderer_on_an_inactive_object_lists_nothing() {
    let (mut world, object, _) = world_with(particles(|_| {}));
    assert_eq!(listed(&world), 1, "active");
    world.set_active(object, false).unwrap();
    assert_eq!(listed(&world), 0, "inactive");
}

#[test]
fn a_camera_that_leaves_the_layer_out_lists_no_particles() {
    let (mut world, _, _) = world_with(particles(|_| {}));
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = Camera {
        culling_mask: 0,
        ..Camera::default()
    };
    world
        .add_component(object, ComponentDesc::Camera(camera))
        .unwrap();
    assert_eq!(listed(&world), 0);
}

#[test]
fn a_particle_renderer_takes_no_root_bone() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let renderer = particles(|renderer| {
        renderer.skin.root = Some(SkinRoot {
            bone: object,
            bind_pose: [1.0; 16],
        });
    });
    assert!(
        world
            .add_component(object, ComponentDesc::MeshRenderer(renderer))
            .is_err()
    );
}

fn caster(world: &mut World, renderer: ComponentHandle, skin_mesh: u64) -> Option<u32> {
    world.set_shadow_mesh_bounds(
        7,
        LocalBounds {
            center: glam::Vec3::ZERO,
            extents: glam::Vec3::ONE,
        },
    );
    world
        .gather_shadow_caster(CasterSource {
            renderer,
            filter: None,
            skin_mesh,
            skin_bounds: None,
            sprite_mode: 0,
        })
        .map(|caster| caster.casting_mode)
}

#[test]
fn a_particle_renderer_casts_from_its_mesh_by_its_casting_mode() {
    for mode in [0, 1] {
        let (mut world, _, handle) =
            world_with(particles(|renderer| renderer.shadow_casting_mode = mode));
        assert_eq!(caster(&mut world, handle, 7), Some(mode), "mode {mode}");
        assert_eq!(caster(&mut world, handle, 0), None, "no mesh, no caster");
    }
}
