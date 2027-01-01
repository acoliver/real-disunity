//! A renderer keeps its frame id while the world's renderer table reorders around it, so the
//! lists that draw it still replay. The world numbers renderers by first appearance in the walk,
//! so one renderer joining or leaving early shifts every later index with nothing else changed.

use std::collections::BTreeMap;

use worldrunner_render_program::ids::{MeshId, RendererId};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, RenderTextureId,
};
use worldrunner_world_simulation::{World, presentation::Camera};

use super::super::flush::OffscreenHost;
use super::super::frame::{Adapted, FrameStorage, Settings, adapt_retained};
use super::flush::host;
use super::gpu::{MESH, Quad, SIDE, target};
use super::lights_gpu::{quad, two_lists};
use super::support::{
    available, camera, material, render_texture, renderer, shader, snapshot, world,
};

/// The snapshot with its renderer table holding the renderers at `order` of the original, in that
/// order. The sets name the same renderers by their new indices and drop the ones left out.
pub(super) fn reordered(original: &GraphicsSnapshot, order: &[usize]) -> GraphicsSnapshot {
    let mut moved = original.clone();
    let table = original.renderers.clone();
    *moved.renderers.make_mut() = order.iter().map(|&old| table[old].clone()).collect();
    let revisions = original.renderer_revisions.clone();
    *moved.renderer_revisions.make_mut() = order.iter().map(|&old| revisions[old]).collect();
    let content_revisions = original.renderer_content_revisions.clone();
    *moved.renderer_content_revisions.make_mut() =
        order.iter().map(|&old| content_revisions[old]).collect();
    for set in moved.renderer_sets.make_mut() {
        let mut named: Vec<u32> = set
            .iter()
            .filter_map(|&old| {
                let old = usize::try_from(old).ok()?;
                let new = order.iter().position(|&kept| kept == old)?;
                u32::try_from(new).ok()
            })
            .collect();
        named.sort_unstable();
        *set = named;
    }
    moved
}

/// A world of `count` renderers on layer 0, each with a mesh of its own, seen by one camera.
fn scene(count: u64) -> (GraphicsSnapshot, Vec<MeshId>) {
    let mut world = world();
    let target = render_texture(&mut world, [8, 8]);
    let camera = camera(
        &mut world,
        Camera::default(),
        glam::Vec3::ZERO,
        glam::Quat::IDENTITY,
    );
    let shader = shader(&mut world, "Draw");
    let material: MaterialId = material(&mut world, shader);
    for number in 0..count {
        renderer(&mut world, 0, MESH + number, vec![Some(material)]);
    }
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    let meshes = (0..count).map(|number| MeshId(MESH + number)).collect();
    (snapshot(&mut world), meshes)
}

struct Adapter {
    storage: FrameStorage,
}

impl Adapter {
    fn new() -> Self {
        Self {
            storage: FrameStorage::default(),
        }
    }

    /// The id of each renderer of the next update, by its mesh.
    fn ids(&mut self, input: &GraphicsSnapshot) -> BTreeMap<MeshId, RendererId> {
        let adapted: Adapted = adapt_retained(
            input.into(),
            (&available(input, 1, &[])).into(),
            &Settings::cameras(),
            (false, None),
            &mut self.storage,
            None,
        );
        let ids: BTreeMap<_, _> = adapted
            .frame
            .renderers
            .iter()
            .map(|(id, renderer)| (renderer.mesh, *id))
            .collect();
        assert_eq!(
            ids.len(),
            adapted.frame.renderers.len(),
            "one renderer per mesh"
        );
        self.storage.recycle(adapted.frame, adapted.placements);
        ids
    }
}

fn distinct(ids: &BTreeMap<MeshId, RendererId>) -> bool {
    let mut held: Vec<_> = ids.values().collect();
    held.sort();
    held.windows(2).all(|pair| pair[0] != pair[1])
}

#[test]
fn reordered_renderer_table_keeps_each_renderers_id() {
    let (world, meshes) = scene(4);
    let mut adapter = Adapter::new();
    let before = adapter.ids(&world);
    assert_eq!(before.len(), 4);

    // The first renderer leaves the front of the table: every later index shifts by one.
    let after = adapter.ids(&reordered(&world, &[1, 2, 3]));
    for mesh in &meshes[1..] {
        assert_eq!(after[mesh], before[mesh], "{mesh:?}");
    }
    assert!(!after.contains_key(&meshes[0]));

    // The same renderers listed in the opposite order.
    let reversed = adapter.ids(&reordered(&world, &[3, 2, 1, 0]));
    let again = adapter.ids(&reordered(&world, &[2, 0, 3, 1]));
    for mesh in &meshes {
        assert_eq!(reversed[mesh], again[mesh], "{mesh:?}");
    }
}

#[test]
fn a_new_renderer_gets_an_id_no_current_renderer_holds() {
    let (world, meshes) = scene(3);
    let mut adapter = Adapter::new();
    let before = adapter.ids(&reordered(&world, &[1, 2]));
    // The new renderer is first in the table, where the old renderers' indices used to start.
    let after = adapter.ids(&world);
    assert!(distinct(&after));
    for mesh in &meshes[1..] {
        assert_eq!(after[mesh], before[mesh], "{mesh:?}");
    }
    assert!(!before.values().any(|id| *id == after[&meshes[0]]));
}

#[test]
fn a_renderer_that_returns_never_takes_an_id_another_renderer_holds() {
    let (world, meshes) = scene(4);
    let mut adapter = Adapter::new();
    let first = adapter.ids(&world);
    let without = adapter.ids(&reordered(&world, &[1, 2, 3]));
    assert!(distinct(&without));
    let back = adapter.ids(&reordered(&world, &[1, 2, 3, 0]));
    assert!(distinct(&back));
    for mesh in &meshes[1..] {
        assert_eq!(back[mesh], first[mesh], "{mesh:?}");
        assert_eq!(without[mesh], first[mesh], "{mesh:?}");
    }
    // A renderer that joins while another is away does not take a held id either.
    let joined = adapter.ids(&reordered(&world, &[0, 2, 3, 1]));
    assert!(distinct(&joined));
}

/// A world that draws the quads of layers 0 and 1 as two lists; a third quad on layer 2 is in the
/// renderer table but in no list.
fn listing_world() -> (World, RenderTextureId) {
    let mut world = super::support::world();
    let drawn = target(&mut world, 8);
    quad(&mut world, "camera", 0, [0.5, 1.0, -0.5, 0.0]);
    quad(&mut world, "camera", 1, [0.5, 1.0, 0.5, 0.0]);
    quad(&mut world, "camera", 2, [0.5, 1.0, 0.0, 0.0]);
    (world, drawn)
}

/// One take of the pipeline on `host`, with the renderer table in the order `table` says.
fn flush(
    host: &mut OffscreenHost,
    world: &mut World,
    drawn: RenderTextureId,
    table: Option<&[usize]>,
) -> Vec<f32> {
    two_lists(world, drawn, (&|_| {}, &|_| {}));
    let request = world
        .request_texture_pixels(drawn, 0, 0, SIDE, SIDE)
        .unwrap();
    let taken = snapshot(world);
    assert_eq!(taken.renderers.len(), 3, "the third renderer is listed");
    let input = table.map_or(taken.clone(), |order| reordered(&taken, order));
    let outcome = host.flush(&input, &Quad).unwrap();
    outcome.apply(world).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    world.take_texture_pixels(request).unwrap()
}

#[test]
fn a_renderer_table_in_another_order_replays_every_list() {
    let (mut world, drawn) = listing_world();
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let seed = flush(&mut host, &mut world, drawn, None);
    let seeded = host.runtime_mut().stats();
    let warm = flush(&mut host, &mut world, drawn, None);
    let warmed = host.runtime_mut().stats();
    assert_eq!(
        (
            warmed.lists_built - seeded.lists_built,
            warmed.lists_replayed - seeded.lists_replayed
        ),
        (0, 2),
        "same order: (built, replayed)"
    );
    // The renderer that no list draws moves to the front, so the two quads' indices shift by one.
    let moved = flush(&mut host, &mut world, drawn, Some(&[2, 0, 1]));
    let after = host.runtime_mut().stats();
    assert_eq!(
        (
            after.lists_built - warmed.lists_built,
            after.lists_replayed - warmed.lists_replayed
        ),
        (0, 2),
        "reordered table: (built, replayed)"
    );
    assert_eq!(moved, warm);
    assert_eq!(seed, warm);
}
