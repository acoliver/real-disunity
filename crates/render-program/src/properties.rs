//! Material and global property values, looked up by name.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::resources::Resource;

/// A value a shader property holds.
#[derive(Clone, Debug, PartialEq)]
pub enum PropertyValue {
    Float(f32),
    /// A signed integer. A member that stores an unsigned integer or a boolean accepts the
    /// values that fit it: zero or more for the first, 0 or 1 for the second.
    Int(i32),
    Uint(u32),
    Bool(bool),
    /// A vector or color; a vector of fewer components uses the leading ones.
    Vector([f32; 4]),
    /// Sixteen floats of a 4 by 4 matrix, element `(row, column)` at index `column * 4 + row`:
    /// the logical values, which a constant layout's storage order places in the buffer.
    Matrix([f32; 16]),
    VectorArray(Vec<[f32; 4]>),
    MatrixArray(Vec<[f32; 16]>),
    /// An integer vector; one of fewer components uses the leading ones.
    IntVector([i32; 4]),
    IntVectorArray(Vec<[i32; 4]>),
    /// A buffer or texture the runtime owns, for a binding to take.
    Resource(Resource),
}

impl PropertyValue {
    /// Equality for retained work: distinguish signed zero and compare NaN payloads.
    #[cfg(feature = "unity")]
    pub(crate) fn same_bits(&self, other: &Self) -> bool {
        fn floats<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
            a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
        }
        fn arrays<const N: usize>(a: &[[f32; N]], b: &[[f32; N]]) -> bool {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| floats(a, b))
        }
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => a.to_bits() == b.to_bits(),
            (Self::Vector(a), Self::Vector(b)) => floats(a, b),
            (Self::Matrix(a), Self::Matrix(b)) => floats(a, b),
            (Self::VectorArray(a), Self::VectorArray(b)) => arrays(a, b),
            (Self::MatrixArray(a), Self::MatrixArray(b)) => arrays(a, b),
            _ => self == other,
        }
    }
}

/// Compare two property readings, including a missing value.
#[cfg(feature = "unity")]
pub(crate) fn same_reading(a: Option<&PropertyValue>, b: Option<&PropertyValue>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same_bits(b),
        (None, None) => true,
        _ => false,
    }
}

/// Named property values, such as a material's or the globals'.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertySet {
    values: BTreeMap<Cow<'static, str>, PropertyValue>,
}

impl PropertySet {
    #[must_use]
    pub fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    pub fn set(&mut self, name: &str, value: PropertyValue) {
        self.values.insert(Cow::Owned(name.to_owned()), value);
    }

    /// [`Self::set`] for a name that lives for the whole program, such as a builtin's: the set
    /// keeps the name as it is and does not copy it.
    pub fn set_static(&mut self, name: &'static str, value: PropertyValue) {
        self.values.insert(Cow::Borrowed(name), value);
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&PropertyValue> {
        self.values.get(name)
    }

    #[cfg(feature = "unity")]
    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Equality for retained work: the same names with values that agree by
    /// [`PropertyValue::same_bits`].
    #[cfg(feature = "unity")]
    pub(crate) fn same_bits(&self, other: &Self) -> bool {
        self.values.len() == other.values.len()
            && self
                .values
                .iter()
                .zip(&other.values)
                .all(|((a_name, a), (b_name, b))| a_name == b_name && a.same_bits(b))
    }

    /// The values in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &PropertyValue)> {
        self.values.iter().map(|(name, value)| (&**name, value))
    }
}

impl Default for PropertySet {
    fn default() -> Self {
        Self::new()
    }
}

/// The value of the first set that has `name`: callers list a material before the globals.
#[must_use]
pub fn lookup<'a>(layers: &[&'a PropertySet], name: &str) -> Option<&'a PropertyValue> {
    layers.iter().find_map(|set| set.get(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILTINS: [&str; 4] = [
        "unity_ObjectToWorld",
        "unity_WorldToObject",
        "unity_WorldTransformParams",
        "unity_LightData",
    ];

    fn value(i: u8) -> PropertyValue {
        PropertyValue::Vector([f32::from(i), 0.0, 1.0, 0.0])
    }

    #[test]
    fn a_static_name_gives_the_set_the_owned_name_gives() {
        let mut owned = PropertySet::new();
        let mut kept = PropertySet::new();
        // Out of name order, with a name the static path replaces and a dynamic name between.
        for (i, name) in (0_u8..).zip(BUILTINS.iter().rev()) {
            owned.set(name, value(i));
            kept.set_static(name, value(i));
            owned.set("_Dynamic", value(i + 10));
            kept.set("_Dynamic", value(i + 10));
        }
        owned.set(BUILTINS[0], value(99));
        kept.set_static(BUILTINS[0], value(99));
        assert_eq!(kept, owned);
        for name in BUILTINS.into_iter().chain(["_Dynamic", "_Absent"]) {
            assert_eq!(kept.get(name), owned.get(name), "{name}");
        }
        let kept_order: Vec<_> = kept.iter().collect();
        assert_eq!(kept_order, owned.iter().collect::<Vec<_>>());
        let names: Vec<_> = kept.iter().map(|(name, _)| name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn a_static_name_and_an_owned_name_replace_each_other() {
        let mut set = PropertySet::new();
        set.set_static(BUILTINS[0], value(1));
        set.set(BUILTINS[0], value(2));
        set.set_static(BUILTINS[1], value(3));
        set.set(BUILTINS[1], value(4));
        assert_eq!(set.iter().count(), 2);
        assert_eq!(set.get(BUILTINS[0]), Some(&value(2)));
        assert_eq!(set.get(BUILTINS[1]), Some(&value(4)));
    }
}
