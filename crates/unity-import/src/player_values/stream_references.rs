//! Layout-order discovery, separate from the resource sink's key ordering.
use std::{fmt::Display, sync::Arc};

#[cfg(test)]
use std::collections::BTreeMap;

use worldrunner_unity_serialized::object::PPtr;

#[cfg(test)]
use worldrunner_unity_serialized::script_data::Value;

use super::{NULL_REFERENCE, REFERENCES, ScriptFields};

use worldrunner_unity_serialized::script_data::Value as OwnedValue;
#[cfg(test)]
use worldrunner_unity_serialized::script_data::Value as BorrowedValue;

pub(crate) enum Resolution {
    Asset(usize),
    Managed(OwnedEntry, Branches),
    Children(Branches),
}

// Sparse: no backing allocation for a record or array without successful references.
#[derive(Default)]
pub(crate) struct Branches(Vec<(usize, Resolution)>);

impl Branches {
    pub(crate) fn of(resolved: Option<&Resolution>) -> &Self {
        static EMPTY: Branches = Branches(Vec::new());
        match resolved {
            Some(Resolution::Children(children)) => children,
            _ => &EMPTY,
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Resolution> {
        let position = self.0.binary_search_by_key(&index, |(at, _)| *at).ok()?;
        Some(&self.0[position].1)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &(usize, Resolution)> {
        self.0.iter()
    }

    fn children(self) -> Option<Resolution> {
        (!self.0.is_empty()).then_some(Resolution::Children(self))
    }
}

/// A registry entry with owned names, so resolutions can outlive the
/// decoded tree they were discovered from.
#[derive(Clone)]
pub(crate) struct OwnedEntry {
    pub(crate) class: String,
    pub(crate) assembly: String,
    pub(crate) data: ScriptFields<Arc<str>>,
}

#[cfg(test)]
fn registry_entry(entry: &BorrowedValue<&str>) -> Option<(i64, OwnedEntry)> {
    let BorrowedValue::Struct(parts) = entry else {
        return None;
    };
    let get = |name: &str| parts.iter().find(|(n, _)| *n == name).map(|(_, v)| v);
    let (
        Some(BorrowedValue::Int(id)),
        Some(BorrowedValue::String(class)),
        Some(BorrowedValue::String(space)),
    ) = (get("rid"), get("class"), get("namespace"))
    else {
        return None;
    };
    let (Some(BorrowedValue::String(assembly)), Some(BorrowedValue::Struct(data))) =
        (get("assembly"), get("data"))
    else {
        return None;
    };
    if *id < 0 || class.is_empty() {
        return None;
    }
    let class = if space.is_empty() {
        class.clone()
    } else {
        format!("{space}.{class}")
    };
    Some((
        *id,
        OwnedEntry {
            class,
            assembly: assembly.clone(),
            data: own_fields(data),
        },
    ))
}

#[cfg(test)]
fn own_fields(fields: &ScriptFields<&str>) -> ScriptFields<Arc<str>> {
    fields
        .iter()
        .map(|(name, value)| (Arc::<str>::from(*name), own_value(value)))
        .collect()
}

#[cfg(test)]
fn own_value(value: &BorrowedValue<&str>) -> OwnedValue<Arc<str>> {
    match value {
        BorrowedValue::Bool(flag) => OwnedValue::Bool(*flag),
        BorrowedValue::Int(n) => OwnedValue::Int(*n),
        BorrowedValue::UInt(n) => OwnedValue::UInt(*n),
        BorrowedValue::Float(n) => OwnedValue::Float(*n),
        BorrowedValue::String(text) => OwnedValue::String(text.clone()),
        BorrowedValue::Object(pptr) => OwnedValue::Object(*pptr),
        BorrowedValue::Array(items) => OwnedValue::Array(items.iter().map(own_value).collect()),
        BorrowedValue::Struct(fields) => OwnedValue::Struct(own_fields(fields)),
        BorrowedValue::Reference(id) => OwnedValue::Reference(*id),
    }
}

#[cfg(test)]
pub(crate) struct Discovery<'d, 'data, 'layout, F> {
    resolve: F,
    differences: &'d mut Vec<String>,
    registry: BTreeMap<i64, &'data Value<&'layout str>>,
    active: Vec<i64>,
}

#[cfg(test)]
impl<'d, 'data, 'layout, F: FnMut(PPtr) -> Result<usize, String>> Discovery<'d, 'data, 'layout, F> {
    pub(crate) fn new(resolve: F, differences: &'d mut Vec<String>) -> Self {
        Self {
            resolve,
            differences,
            registry: BTreeMap::new(),
            active: Vec::new(),
        }
    }

    pub(crate) fn fields(
        &mut self,
        place: &dyn Display,
        fields: &'data ScriptFields<&'layout str>,
    ) -> Branches {
        if let Some((_, Value::Array(entries))) =
            fields.iter().find(|(name, _)| *name == REFERENCES)
        {
            self.registry = entries
                .iter()
                .filter_map(|entry| Some((registry_entry(entry)?.0, entry)))
                .collect();
        }
        Branches(
            fields
                .iter()
                .enumerate()
                .filter_map(|(i, (name, value))| {
                    if *name == REFERENCES {
                        return None;
                    }
                    self.value(&format_args!("{place}.{name}"), value)
                        .map(|resolution| (i, resolution))
                })
                .collect(),
        )
    }

    fn value(
        &mut self,
        place: &dyn Display,
        value: &'data Value<&'layout str>,
    ) -> Option<Resolution> {
        match value {
            Value::Struct(fields) => self.fields(place, fields).children(),
            Value::Array(items) => Branches(
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        self.value(&format_args!("{place}[{i}]"), item)
                            .map(|resolution| (i, resolution))
                    })
                    .collect(),
            )
            .children(),
            Value::Object(pptr) if !pptr.is_null() => match (self.resolve)(*pptr) {
                Ok(index) => Some(Resolution::Asset(index)),
                Err(reason) => {
                    self.differences.push(format!("{place}: {reason}"));
                    None
                }
            },
            Value::Reference(id) => self.managed(place, *id),
            _ => None,
        }
    }

    fn managed(&mut self, place: &dyn Display, id: i64) -> Option<Resolution> {
        if id == NULL_REFERENCE {
            return None;
        }
        if self.active.contains(&id) {
            self.differences.push(format!(
                "{place}: [SerializeReference] value {id} contains itself"
            ));
            return None;
        }
        let Some(value) = self.registry.remove(&id) else {
            self.differences.push(format!(
                "{place}: [SerializeReference] value {id} is not in the object's reference registry"
            ));
            return None;
        };
        let (_, entry) = registry_entry(value).expect("registry holds valid entries");
        self.active.push(id);
        let children = match value {
            Value::Struct(parts) => {
                let data =
                    parts
                        .iter()
                        .find(|(name, _)| *name == "data")
                        .and_then(|(_, v)| match v {
                            Value::Struct(fields) => Some(fields),
                            _ => None,
                        });
                match data {
                    Some(fields) => self.fields(place, fields),
                    None => Branches::default(),
                }
            }
            _ => Branches::default(),
        };
        self.active.pop();
        self.registry.insert(id, value);
        Some(Resolution::Managed(entry, children))
    }
}

/// Owned-name discovery, mirroring [`Discovery`] over `ScriptFields<Arc<str>>`:
/// same layout-order walk, same differences, resolutions that own their
/// registry entries so they can cross threads.
pub(crate) struct OwnedDiscovery<'d, F> {
    resolve: F,
    differences: &'d mut Vec<String>,
    // Reference-registry entries, kept in array order. `managed` removes and
    // reinserts the one it walks so a re-entrant reference sees it as in use;
    // the scan is short because only a handful of managed values exist.
    registry: Vec<(i64, OwnedEntry, &'d OwnedValue<Arc<str>>)>,
    active: Vec<i64>,
}

impl<'d, F: FnMut(PPtr) -> Result<usize, String>> OwnedDiscovery<'d, F> {
    pub(crate) fn new(resolve: F, differences: &'d mut Vec<String>) -> Self {
        Self {
            resolve,
            differences,
            registry: Vec::new(),
            active: Vec::new(),
        }
    }

    pub(crate) fn fields(
        &mut self,
        place: &dyn Display,
        fields: &'d ScriptFields<Arc<str>>,
    ) -> Branches {
        if let Some((_, OwnedValue::Array(entries))) =
            fields.iter().find(|(name, _)| name.as_ref() == REFERENCES)
        {
            // One slot per id with the last entry winning, as the borrowed
            // discovery's map keeps it.
            self.registry.clear();
            for (id, parsed, entry) in entries.iter().filter_map(|entry| {
                owned_registry_entry(entry).map(|(id, parsed)| (id, parsed, entry))
            }) {
                match self.registry.iter_mut().find(|(key, _, _)| *key == id) {
                    Some(slot) => *slot = (id, parsed, entry),
                    None => self.registry.push((id, parsed, entry)),
                }
            }
        }
        Branches(
            fields
                .iter()
                .enumerate()
                .filter_map(|(i, (name, value))| {
                    if name.as_ref() == REFERENCES {
                        return None;
                    }
                    self.value(&format_args!("{place}.{name}"), value)
                        .map(|resolution| (i, resolution))
                })
                .collect(),
        )
    }

    fn value(
        &mut self,
        place: &dyn Display,
        value: &'d OwnedValue<Arc<str>>,
    ) -> Option<Resolution> {
        match value {
            OwnedValue::Struct(fields) => self.fields(place, fields).children(),
            OwnedValue::Array(items) => Branches(
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        self.value(&format_args!("{place}[{i}]"), item)
                            .map(|resolution| (i, resolution))
                    })
                    .collect(),
            )
            .children(),
            OwnedValue::Object(pptr) if !pptr.is_null() => match (self.resolve)(*pptr) {
                Ok(index) => Some(Resolution::Asset(index)),
                Err(reason) => {
                    self.differences.push(format!("{place}: {reason}"));
                    None
                }
            },
            OwnedValue::Reference(id) => self.managed(place, *id),
            _ => None,
        }
    }

    fn managed(&mut self, place: &dyn Display, id: i64) -> Option<Resolution> {
        if id == NULL_REFERENCE {
            return None;
        }
        if self.active.contains(&id) {
            self.differences.push(format!(
                "{place}: [SerializeReference] value {id} contains itself"
            ));
            return None;
        }
        let Some(pos) = self.registry.iter().position(|(key, _, _)| *key == id) else {
            self.differences.push(format!(
                "{place}: [SerializeReference] value {id} is not in the object's reference registry"
            ));
            return None;
        };
        let (_, entry, value) = self.registry.remove(pos);
        self.active.push(id);
        let children = match value {
            OwnedValue::Struct(parts) => {
                let data = parts
                    .iter()
                    .find(|(name, _)| name.as_ref() == "data")
                    .and_then(|(_, v)| match v {
                        OwnedValue::Struct(fields) => Some(fields),
                        _ => None,
                    });
                match data {
                    Some(fields) => self.fields(place, fields),
                    None => Branches::default(),
                }
            }
            _ => Branches::default(),
        };
        self.active.pop();
        self.registry.push((id, entry.clone(), value));
        Some(Resolution::Managed(entry, children))
    }
}

fn owned_registry_entry(entry: &OwnedValue<Arc<str>>) -> Option<(i64, OwnedEntry)> {
    let OwnedValue::Struct(parts) = entry else {
        return None;
    };
    let get = |name: &str| {
        parts
            .iter()
            .find(|(n, _)| n.as_ref() == name)
            .map(|(_, v)| v)
    };
    let (
        Some(OwnedValue::Int(id)),
        Some(OwnedValue::String(class)),
        Some(OwnedValue::String(space)),
    ) = (get("rid"), get("class"), get("namespace"))
    else {
        return None;
    };
    let (Some(OwnedValue::String(assembly)), Some(OwnedValue::Struct(data))) =
        (get("assembly"), get("data"))
    else {
        return None;
    };
    if *id < 0 || class.is_empty() {
        return None;
    }
    let class = if space.is_empty() {
        class.clone()
    } else {
        format!("{space}.{class}")
    };
    Some((
        *id,
        OwnedEntry {
            class,
            assembly: assembly.clone(),
            data: data.clone(),
        },
    ))
}
