//! Layout-order discovery, separate from the resource sink's key ordering.
use std::{collections::BTreeMap, fmt::Display};

use worldrunner_unity_serialized::{object::PPtr, script_data::Value};

use super::{NULL_REFERENCE, REFERENCES, RegistryEntry, ScriptFields, registry_entry};

pub(super) enum Resolution<'data, 'layout> {
    Asset(usize),
    Managed(RegistryEntry<'data, 'layout>, Branches<'data, 'layout>),
    Children(Branches<'data, 'layout>),
}

// Sparse: no backing allocation for a record or array without successful references.
#[derive(Default)]
pub(super) struct Branches<'data, 'layout>(Vec<(usize, Resolution<'data, 'layout>)>);

impl<'data, 'layout> Branches<'data, 'layout> {
    pub(super) fn of<'a>(resolved: Option<&'a Resolution<'data, 'layout>>) -> &'a Self {
        static EMPTY: Branches<'static, 'static> = Branches(Vec::new());
        match resolved {
            Some(Resolution::Children(children)) => children,
            _ => &EMPTY,
        }
    }

    pub(super) fn get(&self, index: usize) -> Option<&Resolution<'data, 'layout>> {
        let position = self.0.binary_search_by_key(&index, |(at, _)| *at).ok()?;
        Some(&self.0[position].1)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &(usize, Resolution<'data, 'layout>)> {
        self.0.iter()
    }

    fn children(self) -> Option<Resolution<'data, 'layout>> {
        (!self.0.is_empty()).then_some(Resolution::Children(self))
    }
}

pub(super) struct Discovery<'d, 'data, 'layout, F> {
    resolve: F,
    differences: &'d mut Vec<String>,
    registry: BTreeMap<i64, &'data Value<&'layout str>>,
    active: Vec<i64>,
}

impl<'d, 'data, 'layout, F: FnMut(PPtr) -> Result<usize, String>> Discovery<'d, 'data, 'layout, F> {
    pub(super) fn new(resolve: F, differences: &'d mut Vec<String>) -> Self {
        Self {
            resolve,
            differences,
            registry: BTreeMap::new(),
            active: Vec::new(),
        }
    }

    pub(super) fn fields(
        &mut self,
        place: &dyn Display,
        fields: &'data ScriptFields<&'layout str>,
    ) -> Branches<'data, 'layout> {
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
    ) -> Option<Resolution<'data, 'layout>> {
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

    fn managed(&mut self, place: &dyn Display, id: i64) -> Option<Resolution<'data, 'layout>> {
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
        let children = self.fields(place, entry.data);
        self.active.pop();
        self.registry.insert(id, value);
        Some(Resolution::Managed(entry, children))
    }
}
