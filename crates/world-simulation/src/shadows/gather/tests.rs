use super::*;
use crate::{
    LocalTransform, MeshFilter, MeshRenderer, ObjectDesc, ParentSpace, WorldSettings,
    shadows::ShadowCaster,
};

fn world() -> World {
    let mut world = World::new(WorldSettings::default()).unwrap();
    world.set_shadow_mesh_bounds(1, bounds(Vec3::ZERO));
    world
}

fn bounds(center: Vec3) -> LocalBounds {
    LocalBounds {
        center,
        extents: Vec3::ONE,
    }
}

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn source(world: &mut World, owner: ObjectHandle) -> CasterSource {
    let renderer = world
        .add_component(owner, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap();
    let filter = world
        .add_component(
            owner,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 1,
                drawn_mesh: 0,
            }),
        )
        .unwrap();
    CasterSource {
        renderer,
        filter: Some(filter),
        skin_mesh: 0,
        skin_bounds: None,
        sprite_mode: 0,
    }
}

fn check(world: &mut World, roster: &[CasterSource]) -> usize {
    let mut kept = Vec::new();
    check_gather(world, roster, true, &mut kept)
}

fn check_gather(
    world: &mut World,
    roster: &[CasterSource],
    replace: bool,
    kept: &mut Vec<(u64, ShadowCaster)>,
) -> usize {
    let sources = || {
        roster
            .iter()
            .copied()
            .zip(0..)
            .map(|(source, id)| (id, source))
    };
    let scan: Vec<_> = sources()
        .filter_map(|(id, source)| {
            world
                .gather_shadow_caster(source)
                .map(|caster| (id, caster))
        })
        .collect();
    BOX_UPDATES.with(|count| count.set(0));
    CASTER_WALKS.with(|count| count.set(0));
    let mut output = Vec::new();
    let emitted = world.visit_shadow_casters(replace.then(sources), |id, caster| {
        output.push((id, caster));
        true
    });
    if emitted {
        *kept = output;
    }
    let updates = BOX_UPDATES.with(std::cell::Cell::get);
    assert_eq!(*kept, scan);
    updates
}

fn move_to(world: &mut World, owner: ObjectHandle, translation: Vec3) {
    world
        .set_local_transform(
            owner,
            LocalTransform {
                translation,
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn perf20_shadow_unchanged_and_one_parent_move_update_zero_and_one_box() {
    let mut world = world();
    let owners: Vec<_> = (0..16).map(|_| object(&mut world)).collect();
    let roster: Vec<_> = owners
        .iter()
        .rev()
        .map(|&owner| source(&mut world, owner))
        .collect();
    let parent = object(&mut world);
    world
        .set_parent(owners[3], Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let cold = check(&mut world, &roster);
    let unchanged = check(&mut world, &roster);
    move_to(&mut world, parent, Vec3::X);
    let moved = check(&mut world, &roster);
    eprintln!("shadow boxes: {cold} cold, {unchanged} unchanged, {moved} after one parent move");
    assert_eq!((cold, unchanged, moved), (16, 0, 1));
}

#[test]
fn perf20_shadow_cache_matches_roster_scan_across_edits() {
    let mut world = world();
    let a = object(&mut world);
    let b = object(&mut world);
    let parent = object(&mut world);
    let first = source(&mut world, a);
    let mut roster = vec![first, source(&mut world, b)];
    check(&mut world, &roster);
    roster.reverse();
    roster.push(CasterSource {
        filter: first.filter,
        ..roster[0]
    });
    check(&mut world, &roster);
    world.set_active(parent, false).unwrap();
    world
        .set_parent(a, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    check(&mut world, &roster);
    world.set_active(parent, true).unwrap();
    world.set_layer(a, 9).unwrap();
    check(&mut world, &roster);
    let mut renderer = MeshRenderer::default();
    for enabled in [false, true] {
        renderer.switches.enabled = enabled;
        world
            .set_component(
                first.renderer,
                ComponentDesc::MeshRenderer(renderer.clone()),
            )
            .unwrap();
        check(&mut world, &roster);
    }
    world.destroy_object(b).unwrap();
    check(&mut world, &roster);
    let next = object(&mut world);
    roster.push(source(&mut world, next));
    check(&mut world, &roster);
}

#[test]
fn perf20_shadow_updates_only_the_box_that_uses_edited_mesh_bounds() {
    let mut world = world();
    let a = object(&mut world);
    let b = object(&mut world);
    let first = source(&mut world, a);
    let roster = [first, source(&mut world, b)];
    check(&mut world, &roster);
    world
        .set_component(
            first.filter.unwrap(),
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 2,
                drawn_mesh: 1,
            }),
        )
        .unwrap();
    check(&mut world, &roster);
    world.set_shadow_mesh_bounds(2, bounds(Vec3::Y));
    let added = check(&mut world, &roster);
    world.set_shadow_mesh_bounds(2, bounds(Vec3::Z));
    let edited = check(&mut world, &roster);
    eprintln!("shadow boxes after external bounds write: {added} added, {edited} edited");
    assert_eq!((added, edited), (1, 1));
    world.remove_component(first.filter.unwrap()).unwrap();
    check(&mut world, &roster);
}

#[test]
fn perf20_shadow_cache_uses_managed_skin_mesh_and_override() {
    let mut world = world();
    let owner = object(&mut world);
    let renderer = world
        .add_component(
            owner,
            ComponentDesc::MeshRenderer(MeshRenderer::of_kind(RendererKind::Skinned)),
        )
        .unwrap();
    let mut source = CasterSource {
        renderer,
        filter: None,
        skin_mesh: 1,
        skin_bounds: Some(bounds(Vec3::X)),
        sprite_mode: 0,
    };
    assert_eq!(check(&mut world, &[source]), 1);
    assert_eq!(check(&mut world, &[source]), 0);
    world.set_shadow_mesh_bounds(1, bounds(Vec3::Y));
    assert_eq!(check(&mut world, &[source]), 0);
    source.skin_mesh = 2;
    assert!(world.gather_shadow_caster(source).is_none());
    assert_eq!(check(&mut world, &[source]), 0);
    world.set_shadow_mesh_bounds(2, bounds(Vec3::Y));
    source.skin_bounds = Some(bounds(Vec3::Z));
    assert_eq!(check(&mut world, &[source]), 1);
    source.skin_bounds = None;
    assert_eq!(check(&mut world, &[source]), 1);
}

#[test]
fn perf20_shadow_cache_keeps_sprite_mode_and_updates_flipped_geometry() {
    use crate::presentation::{Sprite, SpritePlacement};
    let mut world = world();
    let owner = object(&mut world);
    let mut sprite = SpriteRenderer {
        sprite: Some(Sprite {
            identity: 0,
            texture: 1,
            rect: [0., 0., 2., 1.],
            pivot: [0., 0.],
            pixels_per_unit: 1.,
            texture_size: [2, 1],
            placement: SpritePlacement::FullRect,
        }),
        ..Default::default()
    };
    let renderer = world
        .add_component(owner, ComponentDesc::Sprite(sprite.clone()))
        .unwrap();
    let mut source = CasterSource {
        renderer,
        filter: None,
        skin_mesh: 0,
        skin_bounds: None,
        sprite_mode: 1,
    };
    assert_eq!(check(&mut world, &[source]), 1);
    source.sprite_mode = 3;
    assert_eq!(check(&mut world, &[source]), 0);
    sprite.flip_x = true;
    world
        .set_component(renderer, ComponentDesc::Sprite(sprite))
        .unwrap();
    assert_eq!(check(&mut world, &[source]), 1);
}

#[test]
fn perf20_shadow_staging_and_full_resync_do_not_keep_stale_boxes() {
    let mut world = world();
    let owner = object(&mut world);
    let source = source(&mut world, owner);
    assert_eq!(check(&mut world, &[source]), 1);
    world.stage_for_test();
    move_to(&mut world, owner, Vec3::X);
    assert_eq!(check(&mut world, &[source]), 1);
    world.roll_back_for_test();
    assert_eq!(check(&mut world, &[source]), 0);
    world
        .apply_edits(&[crate::ObjectEdit::Translation(owner, Vec3::Y)])
        .unwrap();
    assert_eq!(check(&mut world, &[source]), 1);
    for i in 0_u16..4100 {
        move_to(&mut world, owner, Vec3::X * f32::from(i));
    }
    assert_eq!(check(&mut world, &[source]), 1);
}

#[test]
fn shadow_gather_only_walks_dirty_casters_in_a_large_hierarchy() {
    let mut world = world();
    let animated = object(&mut world);
    let mut roster = Vec::new();
    for branch in 0..16 {
        let parent = if branch == 0 {
            animated
        } else {
            object(&mut world)
        };
        for _ in 0..32 {
            let owner = object(&mut world);
            world
                .set_parent(owner, Some(parent), ParentSpace::KeepLocal)
                .unwrap();
            roster.push(source(&mut world, owner));
        }
    }
    let mut kept = Vec::new();
    assert_eq!(check_gather(&mut world, &roster, true, &mut kept), 512);
    let steady = (
        check_gather(&mut world, &roster, false, &mut kept),
        CASTER_WALKS.with(std::cell::Cell::get),
    );
    move_to(&mut world, animated, Vec3::Y);
    let animated = (
        check_gather(&mut world, &roster, false, &mut kept),
        CASTER_WALKS.with(std::cell::Cell::get),
    );
    // Unrelated writes can wrap the presentation ledger in one update.
    let noise = object(&mut world);
    for i in 0_u16..4200 {
        move_to(&mut world, noise, Vec3::X * f32::from(i));
    }
    let churn = (
        check_gather(&mut world, &roster, false, &mut kept),
        CASTER_WALKS.with(std::cell::Cell::get),
    );
    eprintln!(
        "(rebuilt, walked): steady {steady:?}, animated {animated:?}, unrelated churn {churn:?}"
    );
    assert_eq!((steady, animated, churn), ((0, 0), (32, 32), (0, 0)));
}

#[test]
fn a_middle_caster_leaving_and_returning_keeps_roster_order_and_pending_output() {
    let mut world = world();
    let owners: Vec<_> = (0..5).map(|_| object(&mut world)).collect();
    let roster: Vec<_> = owners
        .iter()
        .map(|&owner| source(&mut world, owner))
        .collect();
    let mut kept = Vec::new();
    check_gather(&mut world, &roster, true, &mut kept);
    let mut renderer = MeshRenderer::default();
    for enabled in [false, true] {
        renderer.switches.enabled = enabled;
        world
            .set_component(
                roster[2].renderer,
                ComponentDesc::MeshRenderer(renderer.clone()),
            )
            .unwrap();
        check_gather(&mut world, &roster, false, &mut kept);
        assert_eq!(kept.len(), if enabled { 5 } else { 4 });
    }
    // A visitor that stops taking records leaves the output pending, so the next call emits
    // every caster again even though nothing changed.
    move_to(&mut world, owners[4], Vec3::X);
    let mut refused = 0;
    assert!(
        world.visit_shadow_casters(None::<std::iter::Empty<_>>, |_, _| {
            refused += 1;
            refused < 3
        })
    );
    let mut again = Vec::new();
    assert!(
        world.visit_shadow_casters(None::<std::iter::Empty<_>>, |id, caster| {
            again.push((id, caster));
            true
        })
    );
    assert_eq!(
        again.iter().map(|&(id, _)| id).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4]
    );
}

/// A caster under `parent`, with the roster warm.
fn caster_under(world: &mut World, parent: ObjectHandle) -> (ObjectHandle, CasterSource) {
    let owner = object(world);
    world
        .set_parent(owner, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let source = source(world, owner);
    (owner, source)
}

// Old World builds and moves thousands of UI objects during its END YEAR turn. Each changed
// object made the roster walk its subtree for casters, about 9% of the turn's game phase in
// RomeTurn42 (gpujob 001560). Subtrees with no caster in them need no walk.
#[test]
fn changes_outside_every_casters_ancestry_walk_no_subtree() {
    let mut world = world();
    let parent = object(&mut world);
    let (_, source) = caster_under(&mut world, parent);
    let mut kept = Vec::new();
    check_gather(&mut world, &[source], true, &mut kept);
    let ui = object(&mut world);
    for _ in 0..64 {
        let child = object(&mut world);
        world
            .set_parent(child, Some(ui), ParentSpace::KeepLocal)
            .unwrap();
        move_to(&mut world, child, Vec3::Y);
    }
    move_to(&mut world, ui, Vec3::X);
    ROOT_WALKS.with(|count| count.set(0));
    check_gather(&mut world, &[source], false, &mut kept);
    assert_eq!(ROOT_WALKS.with(std::cell::Cell::get), 0);

    move_to(&mut world, parent, Vec3::Z);
    ROOT_WALKS.with(|count| count.set(0));
    check_gather(&mut world, &[source], false, &mut kept);
    assert_eq!(ROOT_WALKS.with(std::cell::Cell::get), 1);
}

// check_gather compares every gather with a full scan, so these follow the bounds.
#[test]
fn a_caster_follows_ancestors_gained_by_reparenting() {
    let mut world = world();
    let parent = object(&mut world);
    let (owner, source) = caster_under(&mut world, parent);
    let mut kept = Vec::new();
    check_gather(&mut world, &[source], true, &mut kept);

    // A new grandparent, then a move of it.
    let grandparent = object(&mut world);
    world
        .set_parent(parent, Some(grandparent), ParentSpace::KeepLocal)
        .unwrap();
    check_gather(&mut world, &[source], false, &mut kept);
    move_to(&mut world, grandparent, Vec3::X * 3.0);
    check_gather(&mut world, &[source], false, &mut kept);

    // The caster itself moves to another new parent, which then moves.
    let other = object(&mut world);
    world
        .set_parent(owner, Some(other), ParentSpace::KeepLocal)
        .unwrap();
    check_gather(&mut world, &[source], false, &mut kept);
    move_to(&mut world, other, Vec3::Y * 5.0);
    check_gather(&mut world, &[source], false, &mut kept);

    // Deactivating and reactivating an ancestor.
    world.set_active(other, false).unwrap();
    check_gather(&mut world, &[source], false, &mut kept);
    world.set_active(other, true).unwrap();
    check_gather(&mut world, &[source], false, &mut kept);
}
