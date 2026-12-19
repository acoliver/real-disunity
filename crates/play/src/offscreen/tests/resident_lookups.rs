//! A mapped draw of a resident mesh costs one lookup in the resident mesh map. Play maps tens of
//! thousands of draws per update, and each extra lookup is a tree walk.

use glam::Mat4;
use std::collections::BTreeSet;
use worldrunner_world_simulation::graphics::{MaterialId, OffscreenWork, TargetRef};

use super::super::bounds::Bounds;
use super::super::frame::{FrameStorage, Settings, adapt_retained};
use super::super::residency::{FrameAssets, Residency, Stored, take_mesh_lookups};
use super::support::{available, material, render_texture, shader, snapshot, world};

const MESH: u64 = (1 << 41) + 5;
const DRAWS: usize = 12;

fn draw_mesh(mesh: u64, material: MaterialId) -> OffscreenWork {
    OffscreenWork::DrawMesh {
        mesh,
        matrix: Mat4::IDENTITY.to_cols_array(),
        material,
        submesh: 0,
        pass: 1,
        block: None,
        instances: 1,
    }
}

/// The identities of the meshes the frame draws, one each.
fn meshes() -> impl Iterator<Item = u64> {
    (MESH..).take(DRAWS)
}

/// A resident mesh that is usable, with a box and one sub-mesh of six indices.
fn resident(residency: &mut Residency, identity: u64) {
    let stored = Stored {
        generation: 1,
        sampler_generation: 0,
        usable: true,
        empty: false,
        last_named: 1,
    };
    let bounds = Bounds {
        min: [-1.0; 3],
        max: [1.0; 3],
    };
    residency.store_mesh(identity, stored, Some(bounds), vec![6]);
}

#[test]
fn a_frame_of_mesh_draws_looks_each_resident_mesh_up_once() {
    let mut world = world();
    let target = render_texture(&mut world, [8, 8]);
    let shader = shader(&mut world, "Flat");
    let material = material(&mut world, shader);
    let identity = Mat4::IDENTITY.to_cols_array();
    let mut works = vec![
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(target)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
        OffscreenWork::SetViewProjection {
            view: identity,
            projection: identity,
        },
    ];
    works.extend(meshes().map(|mesh| draw_mesh(mesh, material)));
    for work in works {
        world.record_offscreen(work).unwrap();
    }
    let snapshot = snapshot(&mut world);
    let offered = available(&snapshot, 2, &[]);
    let mut residency = Residency::default();
    for mesh in meshes() {
        resident(&mut residency, mesh);
    }
    let wanted = BTreeSet::new();
    take_mesh_lookups();

    let adapted = adapt_retained(
        (&snapshot).into(),
        FrameAssets::resident(&offered, &residency, &wanted),
        &Settings::default(),
        (false, None),
        &mut FrameStorage::default(),
        None,
    );

    assert_eq!(adapted.report.built_by_kind["DrawMesh"], DRAWS);
    assert_eq!(take_mesh_lookups(), DRAWS);
}
