//! Material and global property values, looked up by name.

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
    values: BTreeMap<String, PropertyValue>,
}

impl PropertySet {
    #[must_use]
    pub fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    pub fn set(&mut self, name: &str, value: PropertyValue) {
        self.values.insert(name.to_owned(), value);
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
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value))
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
