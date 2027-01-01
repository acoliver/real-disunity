//! Material and global property values, looked up by name.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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

/// A property name with its hash, so a caller that reads one name from many sets hashes it once.
#[derive(Clone, Copy)]
pub(crate) struct NameKey<'a> {
    name: &'a str,
    hash: u64,
}

impl<'a> NameKey<'a> {
    pub(crate) fn new(name: &'a str) -> Self {
        Self::with_hash(name, hash_name(name))
    }

    /// For a name whose [`hash_name`] the caller kept.
    pub(crate) fn with_hash(name: &'a str, hash: u64) -> Self {
        Self { name, hash }
    }
}

/// A multiplicative hash of the name's bytes, eight at a time.
pub(crate) fn hash_name(name: &str) -> u64 {
    const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;
    name.as_bytes().chunks(8).fold(0, |hash, chunk| {
        let mut word = [0; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        (hash.rotate_left(5) ^ u64::from_le_bytes(word)).wrapping_mul(MULTIPLIER)
    })
}

const FILTER_WORDS: usize = 32;

/// One bit per hashed name: a clear bit proves the set lacks the name, so a lookup of an absent
/// name skips the string search.
#[derive(Clone, Debug)]
struct NameFilter([u64; FILTER_WORDS]);

impl NameFilter {
    /// The word and bit of a hash, from its top eleven bits, which a multiplicative hash mixes
    /// best.
    fn position(hash: u64) -> (usize, u64) {
        let [.., high, higher] = hash.to_le_bytes();
        let bit = usize::from(u16::from_le_bytes([high, higher]) >> 5);
        (bit / 64, 1 << (bit % 64))
    }

    fn insert(&mut self, hash: u64) {
        let (word, mask) = Self::position(hash);
        self.0[word] |= mask;
    }

    fn may_contain(&self, hash: u64) -> bool {
        let (word, mask) = Self::position(hash);
        self.0[word] & mask != 0
    }
}

static NEXT_STAMP: AtomicU64 = AtomicU64::new(1);

/// A run of named values in name order, shared between copies of a set until one is edited.
type Chunk = Vec<(Cow<'static, str>, PropertyValue)>;

/// Named property values, such as a material's or the globals'.
#[derive(Clone)]
pub struct PropertySet {
    chunks: Vec<Arc<Chunk>>,
    filter: NameFilter,
    /// 0 for an empty set, otherwise a number no other content shares: set on every change and
    /// kept by a clone, which holds the same values.
    stamp: u64,
}

/// Prints the values only: the name filter follows from them and the stamp is identity, so two
/// sets with the same values print the same.
impl std::fmt::Debug for PropertySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PropertySet")
            .field("values", &ValuesDebug(self))
            .finish_non_exhaustive()
    }
}

struct ValuesDebug<'a>(&'a PropertySet);

impl std::fmt::Debug for ValuesDebug<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.0.iter()).finish()
    }
}

impl PartialEq for PropertySet {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

const CHUNK_CAPACITY: usize = 32;

impl PropertySet {
    #[must_use]
    pub fn new() -> Self {
        Self {
            chunks: Vec::new(),
            filter: NameFilter([0; FILTER_WORDS]),
            stamp: 0,
        }
    }

    pub fn set(&mut self, name: &str, value: PropertyValue) {
        if let Some((chunk, position)) = self.value_position(name) {
            Arc::make_mut(&mut self.chunks[chunk])[position].1 = value;
            self.changed(hash_name(name));
            return;
        }
        self.set_value(Cow::Owned(name.to_owned()), value);
    }

    fn value_position(&self, name: &str) -> Option<(usize, usize)> {
        let index = self.chunk_index(name);
        self.chunks.get(index).and_then(|chunk| {
            chunk
                .binary_search_by(|(held, _)| held.as_ref().cmp(name))
                .ok()
                .map(|position| (index, position))
        })
    }

    /// Records a change under a name with this hash.
    fn changed(&mut self, hash: u64) {
        self.filter.insert(hash);
        self.stamp = NEXT_STAMP.fetch_add(1, Ordering::Relaxed);
    }

    /// [`Self::set`] for a name that lives for the whole program, such as a builtin's: the set
    /// keeps the name as it is and does not copy it.
    pub fn set_static(&mut self, name: &'static str, value: PropertyValue) {
        if let Some((chunk, position)) = self.value_position(name) {
            Arc::make_mut(&mut self.chunks[chunk])[position].1 = value;
            self.changed(hash_name(name));
            return;
        }
        self.set_value(Cow::Borrowed(name), value);
    }

    fn set_value(&mut self, name: Cow<'static, str>, value: PropertyValue) {
        self.changed(hash_name(&name));
        let index = self.chunk_index(&name);
        if self.chunks.is_empty() {
            self.chunks.push(Arc::new(vec![(name, value)]));
            return;
        }
        let index = index.min(self.chunks.len() - 1);
        let chunk = Arc::make_mut(&mut self.chunks[index]);
        match chunk.binary_search_by(|(held, _)| held.as_ref().cmp(name.as_ref())) {
            Ok(position) => chunk[position].1 = value,
            Err(position) => {
                chunk.insert(position, (name, value));
                if chunk.len() > CHUNK_CAPACITY {
                    let right = chunk.split_off(CHUNK_CAPACITY / 2);
                    self.chunks.insert(index + 1, Arc::new(right));
                }
            }
        }
    }

    fn chunk_index(&self, name: &str) -> usize {
        self.chunks
            .partition_point(|chunk| chunk.last().is_some_and(|(last, _)| last.as_ref() < name))
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&PropertyValue> {
        let index = self.chunk_index(name);
        self.chunks.get(index).and_then(|chunk| {
            chunk
                .binary_search_by(|(held, _)| held.as_ref().cmp(name))
                .ok()
                .map(|position| &chunk[position].1)
        })
    }

    /// Equal stamps mean equal values: every change gives the set a stamp no other content has,
    /// and an empty set has 0.
    #[cfg(any(feature = "unity", test))]
    pub(crate) fn stamp(&self) -> u64 {
        self.stamp
    }

    /// [`Self::get`] for a name whose hash the caller holds: a set that cannot hold the name
    /// answers without searching.
    pub(crate) fn get_keyed(&self, key: NameKey<'_>) -> Option<&PropertyValue> {
        if self.filter.may_contain(key.hash) {
            self.get(key.name)
        } else {
            None
        }
    }

    #[cfg(feature = "unity")]
    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Equality for retained work: the same names with values that agree by
    /// [`PropertyValue::same_bits`].
    #[cfg(feature = "unity")]
    pub(crate) fn same_bits(&self, other: &Self) -> bool {
        if self.stamp != 0 && self.stamp == other.stamp {
            return true;
        }
        let self_len: usize = self.chunks.iter().map(|chunk| chunk.len()).sum();
        let other_len: usize = other.chunks.iter().map(|chunk| chunk.len()).sum();
        if self_len != other_len {
            return false;
        }
        if self.chunks.len() == other.chunks.len()
            && self
                .chunks
                .iter()
                .zip(&other.chunks)
                .all(|(a, b)| a.len() == b.len())
        {
            return self.chunks.iter().zip(&other.chunks).all(|(a, b)| {
                Arc::ptr_eq(a, b)
                    || a.iter()
                        .zip(b.iter())
                        .all(|((a_name, a), (b_name, b))| a_name == b_name && a.same_bits(b))
            });
        }
        self.iter()
            .zip(other.iter())
            .all(|((a_name, a), (b_name, b))| a_name == b_name && a.same_bits(b))
    }

    /// The values in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &PropertyValue)> {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.iter().map(|(name, value)| (name.as_ref(), value)))
    }

    #[cfg(all(test, feature = "unity"))]
    fn rechunk_for_test(&mut self, size: usize) {
        let values: Vec<_> = self
            .iter()
            .map(|(name, value)| (Cow::Owned(name.to_owned()), value.clone()))
            .collect();
        self.chunks = values
            .chunks(size)
            .map(|chunk| Arc::new(chunk.to_vec()))
            .collect();
    }

    #[cfg(test)]
    fn chunk_identity(&self, name: &str) -> Option<usize> {
        self.chunks
            .iter()
            .find(|chunk| {
                chunk
                    .first()
                    .is_some_and(|(first, _)| first.as_ref() <= name)
                    && chunk.last().is_some_and(|(last, _)| last.as_ref() >= name)
            })
            .map(|chunk| Arc::as_ptr(chunk) as usize)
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
    lookup_keyed(layers, NameKey::new(name))
}

/// [`lookup`] for a name hashed once.
pub(crate) fn lookup_keyed<'a>(
    layers: &[&'a PropertySet],
    key: NameKey<'_>,
) -> Option<&'a PropertyValue> {
    layers.iter().find_map(|set| set.get_keyed(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const BUILTINS: [&str; 4] = [
        "unity_ObjectToWorld",
        "unity_WorldToObject",
        "unity_WorldTransformParams",
        "unity_LightData",
    ];

    fn value(i: u8) -> PropertyValue {
        PropertyValue::Vector([f32::from(i), 0.0, 1.0, 0.0])
    }

    fn chunk_identity(set: &PropertySet, name: &str) -> Option<usize> {
        set.chunk_identity(name)
    }

    #[test]
    fn editing_a_copy_keeps_untouched_chunks_shared() {
        let mut original = PropertySet::new();
        for i in 0..70 {
            original.set(&format!("name-{i:03}"), value(i));
        }
        assert!(original.chunks.len() > 1);
        assert!(original.chunks.iter().any(|chunk| chunk.len() > 1));
        let mut copy = original.clone();
        copy.set("name-035", value(99));
        for (name, n) in [("name-000", 0), ("name-060", 60)] {
            assert_eq!(chunk_identity(&original, name), chunk_identity(&copy, name));
            assert_eq!(original.get(name), Some(&value(n)));
        }
        assert_ne!(
            chunk_identity(&original, "name-035"),
            chunk_identity(&copy, "name-035")
        );
        assert_eq!(original.get("name-035"), Some(&value(35)));
        assert_eq!(copy.get("name-035"), Some(&value(99)));
    }

    #[test]
    fn mixed_updates_match_a_name_ordered_map() {
        let mut set = PropertySet::new();
        let mut expected = BTreeMap::new();
        for i in (0..240_u16).map(|i| (i * 97) % 240) {
            let name = format!("name-{i:03}");
            let n = u8::try_from(i % 200).unwrap();
            if i % 2 == 0 {
                set.set(&name, value(n));
            } else {
                set.set_static(Box::leak(name.clone().into_boxed_str()), value(n));
            }
            expected.insert(name, value(n));
        }
        for i in (0..240_u16).step_by(3) {
            let name = format!("name-{i:03}");
            let n = u8::try_from((i + 1) % 200).unwrap();
            if i % 2 == 0 {
                set.set(&name, value(n));
            } else {
                set.set_static(Box::leak(name.clone().into_boxed_str()), value(n));
            }
            expected.insert(name, value(n));
        }
        assert_eq!(set.iter().count(), expected.len());
        for (name, expected_value) in &expected {
            assert_eq!(set.get(name), Some(expected_value), "{name}");
            assert_eq!(
                set.get_keyed(NameKey::new(name)),
                Some(expected_value),
                "{name}"
            );
        }
        let actual: Vec<_> = set
            .iter()
            .map(|(name, value)| (name.to_owned(), value.clone()))
            .collect();
        assert_eq!(actual, expected.into_iter().collect::<Vec<_>>());
    }

    #[cfg(feature = "unity")]
    #[test]
    fn equality_does_not_depend_on_chunk_boundaries() {
        let mut first = PropertySet::new();
        for i in 0..70 {
            first.set(&format!("name-{i:03}"), value(i));
        }
        let mut second = first.clone();
        second.rechunk_for_test(17);
        let first_lengths: Vec<_> = first.chunks.iter().map(|chunk| chunk.len()).collect();
        let second_lengths: Vec<_> = second.chunks.iter().map(|chunk| chunk.len()).collect();
        assert_ne!(first_lengths, second_lengths);
        assert_eq!(first, second);
        assert!(first.same_bits(&second));
        second.set("name-035", value(99));
        assert_ne!(first, second);
        assert!(!first.same_bits(&second));
    }

    #[cfg(feature = "unity")]
    #[test]
    fn equality_and_same_bits_keep_float_semantics() {
        let mut nan = PropertySet::new();
        nan.set("_A", PropertyValue::Float(f32::NAN));
        let copy = nan.clone();
        assert!(nan.same_bits(&copy));
        assert_ne!(nan, copy);
        let mut positive_zero = PropertySet::new();
        positive_zero.set("_A", PropertyValue::Float(0.0));
        let mut negative_zero = PropertySet::new();
        negative_zero.set("_A", PropertyValue::Float(-0.0));
        assert_eq!(positive_zero, negative_zero);
        assert!(!positive_zero.same_bits(&negative_zero));
    }

    #[test]
    fn small_sets_iter_in_name_order_and_get_each_value() {
        for count in 1..=4_u8 {
            let mut set = PropertySet::new();
            for i in (0..count).rev() {
                let name = format!("name-{i}");
                set.set(&name, value(i));
            }
            let actual: Vec<_> = set
                .iter()
                .map(|(name, value)| (name.to_owned(), value.clone()))
                .collect();
            let expected: Vec<_> = (0..count)
                .map(|i| (format!("name-{i}"), value(i)))
                .collect();
            assert_eq!(actual, expected);
            for i in 0..count {
                assert_eq!(set.get(&format!("name-{i}")), Some(&value(i)));
            }
        }
    }

    fn assert_chunk_shape(set: &PropertySet, expected_count: usize) {
        assert_eq!(set.chunks.len(), expected_count);
        assert!(
            set.chunks
                .iter()
                .all(|chunk| (1..=CHUNK_CAPACITY).contains(&chunk.len()))
        );
    }

    fn insertion_indices(order: usize, count: usize) -> Vec<usize> {
        match order {
            0 => (0..count).collect(),
            1 => (0..count).rev().collect(),
            _ => (0..count).map(|i| (i * 97) % count).collect(),
        }
    }

    fn assert_insertion_order_chunks(order: usize) {
        for count in 1..=4 {
            let mut set = PropertySet::new();
            for index in insertion_indices(order, count) {
                set.set(
                    &format!("name-{index:03}"),
                    value(u8::try_from(index).unwrap()),
                );
            }
            assert_chunk_shape(&set, 1);
        }
        let mut thirty_two = PropertySet::new();
        for index in insertion_indices(order, 32) {
            thirty_two.set(
                &format!("name-{index:03}"),
                value(u8::try_from(index).unwrap()),
            );
        }
        assert_chunk_shape(&thirty_two, 1);
        let mut two_forty = PropertySet::new();
        for index in insertion_indices(order, 240) {
            two_forty.set(
                &format!("name-{index:03}"),
                value(u8::try_from(index).unwrap()),
            );
        }
        assert!(
            two_forty.chunks.len() <= 15,
            "order {order} has {} chunks",
            two_forty.chunks.len()
        );
        assert!(
            two_forty
                .chunks
                .iter()
                .all(|chunk| (1..=CHUNK_CAPACITY).contains(&chunk.len()))
        );
    }

    #[test]
    fn ascending_insertions_use_bounded_chunks() {
        assert_insertion_order_chunks(0);
    }

    #[test]
    fn descending_insertions_use_bounded_chunks() {
        assert_insertion_order_chunks(1);
    }

    #[test]
    fn mixed_insertions_use_bounded_chunks() {
        assert_insertion_order_chunks(2);
    }

    #[test]
    fn overwriting_a_name_keeps_the_held_name() {
        let mut set = PropertySet::new();
        set.set_static("held-name", value(1));
        let held_ptr = match &set.chunks[0][0].0 {
            Cow::Borrowed(name) => name.as_ptr(),
            Cow::Owned(_) => panic!("static name was not held as borrowed"),
        };
        set.set("held-name", value(2));
        match &set.chunks[0][0].0 {
            Cow::Borrowed(name) => assert_eq!(name.as_ptr(), held_ptr),
            Cow::Owned(_) => panic!("overwrite replaced the held name"),
        }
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

    #[cfg(feature = "unity")]
    #[test]
    fn every_change_gives_a_stamp_no_earlier_content_had() {
        let mut first = PropertySet::new();
        let mut second = PropertySet::new();
        let mut seen = vec![first.stamp()];
        for round in 0..4_u8 {
            first.set("_A", value(round));
            seen.push(first.stamp());
            first.set_static(BUILTINS[usize::from(round)], value(round));
            seen.push(first.stamp());
            // The same name and value again is still a change a reader cannot tell apart.
            first.set("_A", value(round));
            seen.push(first.stamp());
            second.set("_A", value(round));
            seen.push(second.stamp());
        }
        let mut sorted = seen.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), seen.len(), "no stamp repeats: {seen:?}");
    }

    #[cfg(feature = "unity")]
    #[test]
    fn sets_with_the_same_values_print_the_same() {
        // Structural comparisons of adapted frames print them; the stamp is identity, not content.
        let mut first = PropertySet::new();
        let mut second = PropertySet::new();
        first.set("_A", value(1));
        second.set("_A", value(1));
        assert_ne!(first.stamp(), second.stamp());
        assert_eq!(format!("{first:#?}"), format!("{second:#?}"));
    }

    #[cfg(feature = "unity")]
    #[test]
    fn a_clone_keeps_the_stamp_until_either_side_changes() {
        let mut set = PropertySet::new();
        set.set("_A", value(1));
        let mut copy = set.clone();
        assert_eq!(copy.stamp(), set.stamp());
        assert_eq!(PropertySet::new().clone().stamp(), 0);
        copy.set_static(BUILTINS[0], value(2));
        assert_ne!(copy.stamp(), set.stamp());
        let before = set.stamp();
        set.set("_B", value(3));
        assert_ne!(set.stamp(), before);
        assert_ne!(set.stamp(), copy.stamp());
    }

    #[cfg(feature = "unity")]
    #[test]
    fn equality_ignores_the_stamp() {
        let mut a = PropertySet::new();
        let mut b = PropertySet::new();
        a.set("_A", value(1));
        b.set_static(BUILTINS[0], value(0));
        b.set("_A", value(1));
        assert_ne!(a, b);
        let mut c = PropertySet::new();
        c.set_static(BUILTINS[0], value(0));
        c.set("_A", value(1));
        assert_ne!(c.stamp(), b.stamp());
        assert_eq!(c, b);
    }

    /// Names that agree in the first eight bytes, in the last, and in length.
    fn awkward_names(random: &mut impl FnMut() -> u64) -> Vec<String> {
        let mut names = Vec::new();
        for i in 0..400_u64 {
            names.push(format!("unity_Prefix{i}"));
            names.push(format!("unity_Prefix_{}_tail", random() % 50));
            names.push(format!("{:08x}{:x}", random() >> 32, random() % 7));
            names.push(format!("_{}", "x".repeat(usize::try_from(i % 40).unwrap())));
            names.push(format!(
                "{}{i}",
                "abcdefgh".repeat(usize::try_from(i % 4).unwrap())
            ));
        }
        names.push(String::new());
        names
    }

    fn generator() -> impl FnMut() -> u64 {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        }
    }

    #[test]
    fn the_name_filter_never_hides_a_name_the_set_holds() {
        let mut random = generator();
        let names = awkward_names(&mut random);
        let mut set = PropertySet::new();
        for (i, name) in names.iter().enumerate() {
            if i % 3 == 0 {
                set.set(name, value(u8::try_from(i % 200).unwrap()));
            } else if i % 3 == 1 {
                // A key the set holds as a borrowed name.
                set.set_static(Box::leak(name.clone().into_boxed_str()), value(1));
            }
        }
        for name in &names {
            assert_eq!(set.get_keyed(NameKey::new(name)), set.get(name), "{name:?}");
        }
        assert!(names.iter().any(|name| set.get(name).is_some()));
        assert!(names.iter().any(|name| set.get(name).is_none()));
        let layers = [&PropertySet::new(), &set];
        for name in &names {
            assert_eq!(lookup(&layers, name), set.get(name), "{name:?}");
        }
    }

    #[test]
    fn lookup_prefers_the_first_layer_and_skips_layers_without_the_name() {
        let (mut front, mut back, empty) =
            (PropertySet::new(), PropertySet::new(), PropertySet::new());
        back.set("_A", value(2));
        back.set("_B", value(3));
        front.set("_B", value(4));
        let layers = [&empty, &front, &back];
        assert_eq!(lookup(&layers, "_A"), Some(&value(2)));
        assert_eq!(lookup(&layers, "_B"), Some(&value(4)));
        assert_eq!(lookup(&layers, "_C"), None);
        assert_eq!(lookup(&[], "_A"), None);
    }
}
