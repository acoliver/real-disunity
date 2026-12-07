use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MutationSample {
    pub calls: u64,
    pub lock_ns: u128,
    pub work_ns: u128,
}

thread_local! {
    static RECORDS: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
}

static MUTATIONS: Mutex<BTreeMap<(u64, String), MutationSample>> = Mutex::new(BTreeMap::new());

pub(crate) fn record_profile(world: u64, category: &str, stage: &str, ns: u128) {
    RECORDS.with_borrow_mut(|records| {
        records.push((
            world,
            format!("[native-{category}] world={world} stage={stage} ns={ns}"),
        ));
    });
}

pub(crate) fn drain_profile_records(world: u64) -> Vec<String> {
    RECORDS.with_borrow_mut(|records| {
        let mut selected = Vec::new();
        records.retain(|(owner, line)| {
            if *owner == world {
                selected.push(line.clone());
                false
            } else {
                true
            }
        });
        selected
    })
}

#[cfg(test)]
pub(crate) fn pending_profile_records(world: u64) -> usize {
    RECORDS.with_borrow(|records| records.iter().filter(|(owner, _)| *owner == world).count())
}

#[cfg(test)]
pub(crate) fn clear_profile_records() {
    RECORDS.with_borrow_mut(Vec::clear);
}

pub(crate) fn record_mutation_sample(world: u64, family: &str, lock_ns: u128, work_ns: u128) {
    let mut samples = MUTATIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let sample = samples.entry((world, family.to_owned())).or_default();
    sample.calls += 1;
    sample.lock_ns += lock_ns;
    sample.work_ns += work_ns;
}

pub(crate) fn take_mutation_samples(world: u64) -> BTreeMap<String, MutationSample> {
    let mut samples = MUTATIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let keys = samples
        .keys()
        .filter(|(owner, _)| *owner == world)
        .cloned()
        .collect::<Vec<_>>();
    keys.into_iter()
        .filter_map(|key| samples.remove(&key).map(|sample| (key.1, sample)))
        .collect()
}

pub(crate) fn mutation_family(file: &'static str) -> &'static str {
    match file.rsplit('/').next().unwrap_or(file) {
        "camera.rs" | "graphics_snapshot.rs" => "presentation",
        name => name.strip_suffix(".rs").unwrap_or(name),
    }
}
