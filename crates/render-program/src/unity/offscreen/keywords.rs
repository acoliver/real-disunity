//! Prepare a material's keyword sets once for each global keyword layer, and keep them across
//! builds.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Arc;

use crate::ids::MaterialId;

use super::build_metrics::BuildMetrics;
use super::dots;
use super::frame::Material;

/// A multiply-rotate hasher for keyword names and small ids. The maps here are never keyed by
/// untrusted input that could choose collisions, and they sit on the planner's per-draw path.
#[derive(Default)]
struct FastHasher(u64);

type FastState = BuildHasherDefault<FastHasher>;

impl FastHasher {
    const SEED: u64 = 0xf135_7aea_2e62_a9c5;

    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(Self::SEED);
    }
}

impl Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for word in &mut words {
            self.add(
                word.iter()
                    .rev()
                    .fold(0, |all, &byte| all << 8 | u64::from(byte)),
            );
        }
        let rest = words.remainder();
        if !rest.is_empty() {
            self.add(
                rest.iter()
                    .rev()
                    .fold(0, |all, &byte| all << 8 | u64::from(byte)),
            );
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.add(u64::from(value));
    }

    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    fn write_usize(&mut self, value: usize) {
        self.add(u64::try_from(value).unwrap_or(u64::MAX));
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeywordSetId(usize);

/// The ids stay valid across builds so retained selections can compare them directly. A set is
/// found by the content of its sorted, distinct names.
#[derive(Default)]
pub(super) struct KeywordSets {
    by_content: HashMap<u64, Vec<KeywordSetId>, FastState>,
    names: Vec<Arc<[String]>>,
}

impl KeywordSets {
    /// The id of the set of `keywords`, which are sorted and distinct. Names are copied only when
    /// the set is new.
    fn intern(&mut self, keywords: &[&str]) -> KeywordSetId {
        let mut hasher = FastHasher::default();
        keywords.hash(&mut hasher);
        let hash = hasher.finish();
        let bucket = self.by_content.entry(hash).or_default();
        let same = |id: &KeywordSetId| {
            let held = &self.names[id.0];
            held.len() == keywords.len() && held.iter().zip(keywords).all(|(a, b)| a == b)
        };
        if let Some(id) = bucket.iter().find(|id| same(id)) {
            return *id;
        }
        let id = KeywordSetId(self.names.len());
        bucket.push(id);
        self.names
            .push(keywords.iter().map(|&name| name.to_owned()).collect());
        id
    }

    pub(super) fn names(&self, id: KeywordSetId) -> Vec<&str> {
        self.names[id.0].iter().map(String::as_str).collect()
    }
}

/// One global keyword slice, by its content.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlobalsId(usize);

struct Prepared {
    /// What the material's keywords were when the sets were prepared. A material whose list
    /// changed prepares again.
    material_keywords: Vec<String>,
    sets: [KeywordSetId; 2],
}

/// The keyword sets of a material under a global keyword slice, kept across builds. An entry is
/// found by the material and the content of the globals and used only while the material's own
/// keyword list is unchanged.
#[derive(Default)]
pub(super) struct PreparedKeywords {
    global_ids: HashMap<Box<[String]>, GlobalsId, FastState>,
    /// The globals the current build has already resolved, by address and length. The frame is
    /// immutable during a build, so an address is stable only until the next one starts.
    in_build: HashMap<(usize, usize), GlobalsId, FastState>,
    entries: HashMap<(MaterialId, GlobalsId), Prepared, FastState>,
    scratch: Vec<&'static str>,
}

impl PreparedKeywords {
    pub(super) fn begin_build(&mut self) {
        self.in_build.clear();
    }

    fn globals_id(&mut self, globals: &[String]) -> GlobalsId {
        let address = (globals.as_ptr().addr(), globals.len());
        if let Some(id) = self.in_build.get(&address) {
            return *id;
        }
        let id = if let Some(id) = self.global_ids.get(globals) {
            *id
        } else {
            let id = GlobalsId(self.global_ids.len());
            self.global_ids.insert(globals.into(), id);
            id
        };
        self.in_build.insert(address, id);
        id
    }

    pub(super) fn get(
        &mut self,
        sets: &mut KeywordSets,
        (id, material): (MaterialId, &Material),
        globals: &[String],
        instanced: bool,
        metrics: Option<&BuildMetrics>,
    ) -> KeywordSetId {
        let key = (id, self.globals_id(globals));
        if let Some(prepared) = self.entries.get(&key)
            && prepared.material_keywords == material.keywords
        {
            return prepared.sets[usize::from(instanced)];
        }
        if let Some(metrics) = metrics {
            metrics
                .material_preparations
                .set(metrics.material_preparations.get() + 1);
        }
        let prepared = Prepared {
            material_keywords: material.keywords.clone(),
            sets: self.prepare(sets, material, globals),
        };
        let sets = prepared.sets;
        self.entries.insert(key, prepared);
        sets[usize::from(instanced)]
    }

    /// The plain and the instanced set, merged and sorted as borrowed names in a buffer that
    /// later misses reuse.
    fn prepare(
        &mut self,
        sets: &mut KeywordSets,
        material: &Material,
        globals: &[String],
    ) -> [KeywordSetId; 2] {
        let mut merged: Vec<&str> = std::mem::take(&mut self.scratch);
        merged.extend(material.keywords.iter().chain(globals).map(String::as_str));
        merged.sort_unstable();
        merged.dedup();
        let plain = sets.intern(&merged);
        if let Err(index) = merged.binary_search(&dots::KEYWORD) {
            merged.insert(index, dots::KEYWORD);
        }
        let instanced = sets.intern(&merged);
        merged.clear();
        // The buffer is empty, so no borrow outlives this call; collecting a mapped empty vector
        // lets the allocation come back at the buffer's long-lived type.
        self.scratch = merged.into_iter().map(|_| "").collect();
        [plain, instanced]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATERIAL: MaterialId = MaterialId(7);

    fn material(keywords: &[&str]) -> Material {
        Material {
            keywords: keywords.iter().map(|name| (*name).to_owned()).collect(),
            ..Material::default()
        }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    struct Rig {
        sets: KeywordSets,
        prepared: PreparedKeywords,
        metrics: BuildMetrics,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                sets: KeywordSets::default(),
                prepared: PreparedKeywords::default(),
                metrics: BuildMetrics::default(),
            }
        }

        /// One build: every `(id, keywords)` material asked plain and instanced against `globals`.
        fn build(
            &mut self,
            globals: &[String],
            materials: &[(MaterialId, Material)],
        ) -> Vec<KeywordSetId> {
            self.prepared.begin_build();
            self.metrics.material_preparations.set(0);
            let mut ids = Vec::new();
            for (id, material) in materials {
                for instanced in [false, true] {
                    ids.push(self.prepared.get(
                        &mut self.sets,
                        (*id, material),
                        globals,
                        instanced,
                        Some(&self.metrics),
                    ));
                }
            }
            ids
        }

        fn prepared(&self) -> usize {
            self.metrics.material_preparations.get()
        }

        fn named(&self, id: KeywordSetId) -> Vec<String> {
            self.sets.names(id).into_iter().map(str::to_owned).collect()
        }
    }

    #[test]
    fn an_unchanged_second_build_prepares_nothing_and_keeps_the_ids() {
        let mut rig = Rig::new();
        let materials = [
            (MATERIAL, material(&["B", "A"])),
            (MaterialId(8), material(&[])),
        ];
        let globals = names(&["G"]);
        let first = rig.build(&globals, &materials);
        assert_eq!(rig.prepared(), 2);
        // The second build sees the same content at another address.
        let moved = globals.clone();
        let second = rig.build(&moved, &materials);
        assert_eq!(rig.prepared(), 0);
        assert_eq!(first, second);
    }

    #[test]
    fn a_changed_material_keyword_list_gets_its_own_set() {
        let mut rig = Rig::new();
        let globals = names(&["G"]);
        let before = rig.build(&globals, &[(MATERIAL, material(&["A"]))]);
        let after = rig.build(&globals, &[(MATERIAL, material(&["A", "B"]))]);
        assert_eq!(rig.prepared(), 1);
        assert_eq!(rig.named(before[0]), names(&["A", "G"]));
        assert_eq!(rig.named(after[0]), names(&["A", "B", "G"]));
        assert_ne!(before[0], after[0]);
        let back = rig.build(&globals, &[(MATERIAL, material(&["A"]))]);
        assert_eq!(back, before);
    }

    #[test]
    fn a_changed_global_keyword_list_gets_its_own_set() {
        let mut rig = Rig::new();
        let materials = [(MATERIAL, material(&["A"]))];
        let before = rig.build(&names(&["G"]), &materials);
        let after = rig.build(&names(&["G", "H"]), &materials);
        assert_eq!(rig.prepared(), 1);
        assert_eq!(rig.named(before[0]), names(&["A", "G"]));
        assert_eq!(rig.named(after[0]), names(&["A", "G", "H"]));
        assert_ne!(before[0], after[0]);
        assert_eq!(rig.build(&names(&["G"]), &materials), before);
        assert_eq!(rig.prepared(), 0);
    }

    #[test]
    fn globals_in_force_at_the_same_time_keep_separate_sets() {
        let mut rig = Rig::new();
        let material = material(&["A"]);
        let (one, two) = (names(&["G"]), names(&["H"]));
        rig.prepared.begin_build();
        let mut get = |globals: &[String]| {
            rig.prepared
                .get(&mut rig.sets, (MATERIAL, &material), globals, false, None)
        };
        let (first, second) = (get(&one), get(&two));
        assert_ne!(first, second);
        assert_eq!((get(&one), get(&two)), (first, second));
    }

    #[test]
    fn order_and_duplicates_do_not_change_the_set() {
        let mut rig = Rig::new();
        let plain = rig.build(&names(&["G", "H"]), &[(MATERIAL, material(&["A", "B"]))]);
        let shuffled = rig.build(
            &names(&["H", "G", "A", "G"]),
            &[(MATERIAL, material(&["B", "A", "B"]))],
        );
        assert_eq!(plain, shuffled);
        assert_eq!(rig.named(plain[0]), names(&["A", "B", "G", "H"]));
    }

    #[test]
    fn the_instanced_variant_adds_the_dots_keyword_in_sorted_place() {
        let mut rig = Rig::new();
        let ids = rig.build(&names(&["Z"]), &[(MATERIAL, material(&["A"]))]);
        assert_eq!(rig.named(ids[0]), names(&["A", "Z"]));
        assert_eq!(rig.named(ids[1]), names(&["A", dots::KEYWORD, "Z"]));
        // A material that already enables it has one set for both variants.
        let both = rig.build(&[], &[(MaterialId(9), material(&[dots::KEYWORD]))]);
        assert_eq!(both[0], both[1]);
        assert_eq!(rig.named(both[0]), names(&[dots::KEYWORD]));
    }

    #[test]
    fn a_hit_allocates_nothing() {
        let mut rig = Rig::new();
        let materials = [(MATERIAL, material(&["B", "A"]))];
        let globals = names(&["G"]);
        rig.build(&globals, &materials);
        // A later build holds the same content at another address.
        let globals = globals.clone();
        rig.prepared.begin_build();
        let (id, material) = &materials[0];
        let measured = allocation_counter::measure(|| {
            for instanced in [false, true] {
                rig.prepared
                    .get(&mut rig.sets, (*id, material), &globals, instanced, None);
            }
        });
        assert_eq!(measured.count_total, 0, "{} bytes", measured.bytes_total);
    }
}
