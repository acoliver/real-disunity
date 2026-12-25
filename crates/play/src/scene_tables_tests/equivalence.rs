//! Updates that follow changed objects only produce what an update over every object does.
//!
//! A seeded random walk edits a world of mesh renderers and its content frame by frame. The
//! real tables and the reference in `oracle` receive identical input, and every frame must
//! produce identical updates and census.
use super::oracle::OldTables;
use super::*;
use crate::scene_census::{SubstitutionCensus, WhiteReason};

/// Content whose meshes, textures and conversion failures the walk edits.
#[derive(Default)]
struct Varying {
    meshes: BTreeMap<u64, SceneMesh>,
    textures: BTreeMap<u64, SceneTexture>,
    failed: BTreeSet<u64>,
}

impl FrameContent for Varying {
    fn mesh(&self, identity: u64) -> Option<&SceneMesh> {
        self.meshes.get(&identity)
    }

    fn texture(&self, identity: u64) -> Option<&SceneTexture> {
        self.textures.get(&identity)
    }

    fn missing_texture(&self, identity: u64) -> WhiteReason {
        if self.failed.contains(&identity) {
            WhiteReason::ConversionFailed
        } else {
            WhiteReason::TexelsNotStored
        }
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }

    fn pick(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn small(&mut self, bound: u8) -> u8 {
        u8::try_from(self.pick(u64::from(bound))).unwrap()
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

const MESHES: u64 = 6;
const TEXTURES: u64 = 6;

struct World {
    rng: Rng,
    objects: Vec<MeshObjectView>,
    retired: Vec<u64>,
    next_id: u64,
    content: Varying,
}

fn random_slots(rng: &mut Rng) -> Vec<MeshSlot> {
    let colours = [[1.0; 4], [1.0, 0.5, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]];
    (0..rng.below(4))
        .map(|_| MeshSlot {
            color: colours[rng.below(colours.len())],
            texture: rng.pick(TEXTURES + 1),
        })
        .collect()
}

impl World {
    fn new(seed: u64) -> Self {
        let mut world = Self {
            rng: Rng(seed),
            objects: Vec::new(),
            retired: Vec::new(),
            next_id: 1,
            content: Varying::default(),
        };
        for _ in 0..24 {
            world.add_object();
        }
        for identity in 100..100 + MESHES {
            world.content.meshes.insert(identity, mesh(1000));
        }
        world
    }

    fn fresh_object(&mut self) -> MeshObjectView {
        let reuse = self.rng.chance(30) && !self.retired.is_empty();
        let object = if reuse {
            let at = self.rng.below(self.retired.len());
            self.retired.swap_remove(at)
        } else {
            self.next_id += 1;
            self.next_id
        };
        let mesh = 100 + self.rng.pick(MESHES);
        let mut view = super::object(object, mesh, at(f32::from(self.rng.small(9)), 0., 0.));
        view.slots = random_slots(&mut self.rng).into();
        view
    }

    fn add_object(&mut self) {
        let view = self.fresh_object();
        if self.objects.iter().all(|held| held.object != view.object) {
            let place = self.rng.below(self.objects.len() + 1);
            self.objects.insert(place, view);
        }
    }

    /// Adds, removals and reorders.
    fn edit_membership(&mut self) {
        let rng = &mut self.rng;
        let retired = &mut self.retired;
        self.objects.retain(|view| {
            let keep = !rng.chance(5);
            if !keep {
                retired.push(view.object);
            }
            keep
        });
        for _ in 0..self.rng.below(4) {
            self.add_object();
        }
        let count = self.objects.len();
        if count > 2 && self.rng.chance(15) {
            let (first, second) = (self.rng.below(count), self.rng.below(count));
            self.objects.swap(first, second);
        }
        if count > 3 && self.rng.chance(5) {
            self.objects[1..count - 1].reverse();
        }
    }

    /// Moves, singular matrices, slot and material edits, and mesh changes.
    fn edit_objects(&mut self) {
        let rng = &mut self.rng;
        for view in &mut self.objects {
            if rng.chance(10) {
                view.local_to_world = at(f32::from(rng.small(9)), 1., 0.);
            }
            if rng.chance(2) {
                view.local_to_world = [0.0; 16];
            }
            if rng.chance(6) {
                view.slots = random_slots(rng).into();
            }
            if rng.chance(3) {
                view.mesh = 100 + rng.pick(MESHES);
            }
        }
    }

    /// Edits the content and says which identities changed, sometimes saying nothing.
    fn edit_content(&mut self) -> Changes {
        let mut changes = Changes::default();
        self.edit_mesh_content(&mut changes);
        self.edit_texture_content(&mut changes);
        changes
    }

    fn edit_mesh_content(&mut self, changes: &mut Changes) {
        let rng = &mut self.rng;
        for identity in 100..100 + MESHES {
            if rng.chance(8) {
                if self.content.meshes.remove(&identity).is_none() {
                    self.content.meshes.insert(identity, mesh(1000));
                }
            } else if rng.chance(8) && self.content.meshes.contains_key(&identity) {
                let size = 1000 + i64::from(rng.small(5)) * 100;
                self.content.meshes.insert(identity, mesh(size));
                changes.meshes.insert(identity);
            }
        }
    }

    fn edit_texture_content(&mut self, changes: &mut Changes) {
        let rng = &mut self.rng;
        for identity in 0..=TEXTURES {
            if rng.chance(10) {
                if self.content.textures.remove(&identity).is_none() {
                    self.content
                        .textures
                        .insert(identity, texture(rng.small(200)));
                }
                if rng.chance(70) {
                    changes.textures.insert(identity);
                }
            } else if rng.chance(8) {
                self.content
                    .textures
                    .insert(identity, texture(rng.small(200)));
                changes.textures.insert(identity);
            }
            if rng.chance(5) && !self.content.failed.remove(&identity) {
                self.content.failed.insert(identity);
            }
        }
    }

    fn step(&mut self) -> Changes {
        if self.rng.chance(20) {
            return Changes::default();
        }
        self.edit_membership();
        self.edit_objects();
        self.edit_content()
    }
}

/// How often the walk produced each kind of update, to show it reaches them all.
#[derive(Default)]
struct Tally {
    adds: usize,
    replaces: usize,
    removes: usize,
    skipped: usize,
    replaced_textures: usize,
    replaced_meshes: usize,
    left_out_frames: usize,
    white_frames: usize,
}

impl Tally {
    fn add(&mut self, update: &FrameUpdate, census: &SubstitutionCensus) {
        self.adds += adds(update).len();
        self.replaces += replaces(update).len();
        self.removes += removes(update).len();
        self.skipped += update.skipped.len();
        self.replaced_textures += update.replaced_textures.len();
        self.replaced_meshes += update.replaced_meshes.len();
        self.left_out_frames += usize::from(!census.left_out.is_empty());
        self.white_frames += usize::from(!census.last_frame.is_empty());
    }
}

fn run(seed: u64, frames: usize, tally: &mut Tally) {
    let mut world = World::new(seed);
    let mut reference = OldTables::new();
    let mut tables = SceneTables::new().unwrap();
    for frame in 0..frames {
        let changes = world.step();
        let expected = reference.update(&world.objects, &world.content, &changes);
        let actual = tables.update(&world.objects, &world.content, &changes);
        assert_eq!(
            format!("{actual:?}"),
            format!("{expected:?}"),
            "seed {seed} frame {frame}"
        );
        assert_eq!(
            tables.census(),
            &reference.census,
            "seed {seed} frame {frame}"
        );
        tally.add(&actual, tables.census());
    }
}

#[test]
fn a_random_walk_over_objects_and_content_matches_the_full_walk_update() {
    let mut tally = Tally::default();
    for seed in [0x9E37_79B9_7F4A_7C15, 7, 0xDEAD_BEEF, 123_456_789, 42] {
        run(seed, 400, &mut tally);
    }
    for (name, count) in [
        ("adds", tally.adds),
        ("replaces", tally.replaces),
        ("removes", tally.removes),
        ("skipped", tally.skipped),
        ("replaced textures", tally.replaced_textures),
        ("replaced meshes", tally.replaced_meshes),
        ("frames with objects left out", tally.left_out_frames),
        ("frames with white renderers", tally.white_frames),
    ] {
        assert!(count > 50, "the walk reached {name} only {count} times");
    }
}

#[test]
fn a_large_frame_with_a_few_moves_matches_the_full_walk_update() {
    let mut world = World::new(99);
    world.objects.clear();
    for object in 1..=600 {
        let mesh = 100 + object % MESHES;
        world.objects.push(super::object(
            object,
            mesh,
            at(f32::from(u16::try_from(object).unwrap()), 0., 0.),
        ));
    }
    let mut reference = OldTables::new();
    let mut tables = SceneTables::new().unwrap();
    for round in 0..20u8 {
        for _ in 0..3 {
            let moved = world.rng.below(world.objects.len());
            world.objects[moved].local_to_world = at(f32::from(round), 2., 0.);
        }
        let none = Changes::default();
        let expected = reference.update(&world.objects, &world.content, &none);
        let actual = tables.update(&world.objects, &world.content, &none);
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert_eq!(tables.census(), &reference.census);
    }
}
