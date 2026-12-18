//! Prepare a material's keyword sets once for each global keyword layer used by a build.

use rustc_hash::FxHashMap;
use std::collections::HashMap;
use std::sync::Arc;

use crate::ids::MaterialId;

use super::build_metrics::BuildMetrics;
use super::dots;
use super::frame::Material;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct KeywordSetId(usize);

/// The ids stay valid across builds so retained selections can compare them directly.
#[derive(Default)]
pub(super) struct KeywordSets {
    ids: HashMap<Arc<[String]>, KeywordSetId>,
    names: Vec<Arc<[String]>>,
}

impl KeywordSets {
    fn intern(&mut self, keywords: Vec<String>) -> KeywordSetId {
        if let Some(id) = self.ids.get(keywords.as_slice()) {
            return *id;
        }
        let id = KeywordSetId(self.names.len());
        let names: Arc<[String]> = keywords.into();
        self.ids.insert(names.clone(), id);
        self.names.push(names);
        id
    }

    pub(super) fn names(&self, id: KeywordSetId) -> Vec<&str> {
        self.names[id.0].iter().map(String::as_str).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialScope {
    material: MaterialId,
    globals: *const String,
    global_count: usize,
}

#[derive(Default)]
pub(super) struct PreparedKeywords(FxHashMap<MaterialScope, [KeywordSetId; 2]>);

impl PreparedKeywords {
    pub(super) fn get(
        &mut self,
        sets: &mut KeywordSets,
        (id, material): (MaterialId, &Material),
        globals: &[String],
        instanced: bool,
        metrics: Option<&BuildMetrics>,
    ) -> KeywordSetId {
        // The material and the global keyword slice both live in the immutable frame.
        let scope = MaterialScope {
            material: id,
            globals: globals.as_ptr(),
            global_count: globals.len(),
        };
        let prepared = self.0.entry(scope).or_insert_with(|| {
            if let Some(metrics) = metrics {
                metrics
                    .material_preparations
                    .set(metrics.material_preparations.get() + 1);
            }
            let mut keywords: Vec<_> = material.keywords.iter().chain(globals).cloned().collect();
            keywords.sort_unstable();
            keywords.dedup();
            let plain = sets.intern(keywords.clone());
            if let Err(index) = keywords.binary_search_by(|name| name.as_str().cmp(dots::KEYWORD)) {
                keywords.insert(index, dots::KEYWORD.to_owned());
            }
            [plain, sets.intern(keywords)]
        });
        prepared[usize::from(instanced)]
    }
}
