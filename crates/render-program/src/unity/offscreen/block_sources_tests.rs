//! The reuse check of a packed block: what it accepts and rejects, and what it reads to decide.

use crate::properties::{PropertySet, PropertyValue, lookup, same_reading};
use crate::unity::buffers::{BufferLayout, Kind, Member, ParamName, StructArray};
use crate::unity::constants::pack_layout;

use super::block_sources::{Sources, member_reads};

fn member(name: ParamName, kind: Kind, shape: (i32, i32, bool), array: i32, offset: i32) -> Member {
    Member {
        name,
        kind,
        rows: shape.0,
        columns: shape.1,
        matrix: shape.2,
        array_size: array,
        offset,
    }
}

fn named(name: &str, kind: Kind, shape: (i32, i32, bool), array: i32, offset: i32) -> Member {
    member(
        ParamName::Named(name.to_owned()),
        kind,
        shape,
        array,
        offset,
    )
}

const VECTOR: (i32, i32, bool) = (1, 4, false);
const MATRIX: (i32, i32, bool) = (4, 4, true);

/// A flat buffer of a vector, a matrix, a vector array, a scalar and an integer vector.
fn flat() -> BufferLayout {
    BufferLayout {
        name: ParamName::Named("UnityPerMaterial".to_owned()),
        size: 160,
        members: vec![
            named("_Color", Kind::Float, VECTOR, 0, 0),
            named("unity_ObjectToWorld", Kind::Float, MATRIX, 0, 16),
            named("_Weights", Kind::Float, VECTOR, 3, 80),
            named("_Scalar", Kind::Float, (1, 1, false), 0, 128),
            named("_Id", Kind::Int, (1, 1, false), 0, 144),
        ],
        structs: Vec::new(),
        editor_structs: Vec::new(),
    }
}

/// A player's struct array of two elements, as the packer places it.
fn structured() -> BufferLayout {
    BufferLayout {
        name: ParamName::Named("Items".to_owned()),
        size: 64,
        members: Vec::new(),
        structs: vec![StructArray {
            name: ParamName::Named("Item".to_owned()),
            index: 0,
            array_size: 2,
            size: 32,
            members: vec![
                named("_ItemWeight", Kind::Float, VECTOR, 0, 0),
                named("_ItemSlot", Kind::Int, VECTOR, 0, 16),
            ],
        }],
        editor_structs: Vec::new(),
    }
}

/// The members of both shapes, an index-named member that no layer can supply, and names the
/// layers hold in several places.
fn wide() -> BufferLayout {
    let mut layout = flat();
    layout
        .members
        .push(member(ParamName::Index(7), Kind::Float, VECTOR, 0, 0));
    layout
        .members
        .push(named("_Absent", Kind::Float, VECTOR, 0, 0));
    layout.structs = structured().structs;
    layout
}

fn vector(x: f32) -> PropertyValue {
    PropertyValue::Vector([x, 1.0, 2.0, 3.0])
}

fn set_of(entries: &[(&str, f32)]) -> PropertySet {
    let mut set = PropertySet::new();
    for (name, x) in entries {
        set.set(name, vector(*x));
    }
    set
}

/// Draw, material, view and globals: `_Color` and `_Scalar` are in two layers each.
fn layers() -> [PropertySet; 4] {
    [
        set_of(&[("unity_ObjectToWorld", 1.0), ("_Filler", 9.0)]),
        set_of(&[("_Color", 2.0), ("_Weights", 3.0), ("_ItemWeight", 4.0)]),
        set_of(&[("_Scalar", 5.0), ("_Id", 6.0)]),
        set_of(&[
            ("_Color", 7.0),
            ("_Scalar", 8.0),
            ("_ItemSlot", 9.0),
            ("_Other", 1.0),
        ]),
    ]
}

fn refs(layers: &[PropertySet]) -> Vec<&PropertySet> {
    layers.iter().collect()
}

/// Member reads spent by `check`.
fn reads_of<R>(check: impl FnOnce() -> R) -> (R, usize) {
    let before = member_reads();
    let result = check();
    (result, member_reads() - before)
}

#[test]
fn layers_that_have_not_changed_are_accepted_without_reading_a_member() {
    let layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    for _ in 0..3 {
        let (accepted, reads) = reads_of(|| sources.matches(&refs(&layers)));
        assert!(accepted);
        assert_eq!(reads, 0);
    }
}

#[test]
fn copies_of_the_layers_are_accepted_without_reading_a_member() {
    let layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    let copies = layers.clone();
    let (accepted, reads) = reads_of(|| sources.matches(&refs(&copies)));
    assert!(accepted);
    assert_eq!(reads, 0);
}

#[test]
fn a_changed_value_of_a_member_the_block_read_is_rejected() {
    for (layer, name) in [
        (0, "unity_ObjectToWorld"),
        (1, "_Weights"),
        (2, "_Id"),
        (3, "_ItemSlot"),
    ] {
        let mut layers = layers();
        let sources = Sources::capture(&wide(), &refs(&layers));
        layers[layer].set(name, vector(-5.0));
        assert!(!sources.matches(&refs(&layers)), "{name}");
    }
}

#[test]
fn a_change_that_only_differs_in_signed_zero_is_rejected() {
    let mut layers = layers();
    layers[1].set("_Weights", PropertyValue::Float(0.0));
    let sources = Sources::capture(&wide(), &refs(&layers));
    layers[1].set("_Weights", PropertyValue::Float(-0.0));
    assert!(!sources.matches(&refs(&layers)));
}

#[test]
fn a_changed_value_the_block_did_not_read_is_accepted_and_then_costs_no_reads() {
    let mut layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    // The material's `_Color` shadows the globals', and `_Other` is no member.
    layers[3].set("_Color", vector(-1.0));
    layers[3].set("_Other", vector(-2.0));
    let (accepted, first) = reads_of(|| sources.matches(&refs(&layers)));
    assert!(accepted);
    assert!(first > 0, "the changed layer needs a comparison");
    let (accepted, again) = reads_of(|| sources.matches(&refs(&layers)));
    assert!(accepted);
    assert_eq!(again, 0, "the accepted layers are remembered");
}

#[test]
fn a_rejection_leaves_the_block_accepting_the_layers_it_was_built_from() {
    let mut layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    let original = layers.clone();
    layers[1].set("_Weights", vector(-5.0));
    assert!(!sources.matches(&refs(&layers)));
    let (accepted, reads) = reads_of(|| sources.matches(&refs(&original)));
    assert!(accepted);
    assert_eq!(reads, 0);
}

#[test]
fn layers_with_a_swapped_order_are_rejected_when_the_first_value_changes() {
    let layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    // `_Color` and `_Scalar` are in both of these layers with different values.
    let swapped = [&layers[0], &layers[3], &layers[2], &layers[1]];
    assert!(!sources.matches(&swapped));
    // Layers that share no name with each other keep every first value when swapped.
    let swapped = [&layers[2], &layers[0], &layers[1], &layers[3]];
    assert!(sources.matches(&swapped));
}

#[test]
fn a_layer_that_gains_a_name_a_later_layer_supplied_is_rejected() {
    let mut layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    layers[0].set("_Scalar", vector(5.0));
    assert!(
        sources.matches(&refs(&layers)),
        "the same value reads the same"
    );
    layers[0].set("_Scalar", vector(55.0));
    assert!(
        !sources.matches(&refs(&layers)),
        "shadows the view's and globals' `_Scalar`"
    );
}

#[test]
fn a_layer_that_gains_a_name_no_layer_had_is_rejected() {
    let mut layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    layers[2].set("_Absent", vector(1.0));
    assert!(!sources.matches(&refs(&layers)));
}

#[test]
fn a_layer_added_in_front_is_checked_by_name() {
    let layers = layers();
    let sources = Sources::capture(&wide(), &refs(&layers));
    let unrelated = set_of(&[("_Nothing", 1.0)]);
    let shadowing = set_of(&[("_Id", 1.0)]);
    let [a, b, c, d] = &layers;
    assert!(sources.matches(&[&unrelated, a, b, c, d]));
    assert!(!sources.matches(&[&shadowing, a, b, c, d]));
    assert!(
        sources.matches(&[b, c, d, a]),
        "same first values without the draw layer first"
    );
    assert!(
        !sources.matches(&[a, b, c]),
        "a dropped layer loses `_ItemSlot` and the rest"
    );
}

#[test]
fn an_index_named_member_reads_as_missing_whatever_the_layers_hold() {
    let layout = BufferLayout {
        members: vec![member(ParamName::Index(3), Kind::Float, VECTOR, 0, 0)],
        ..flat()
    };
    let layers = [set_of(&[("3", 1.0), ("", 1.0)])];
    let sources = Sources::capture(&layout, &refs(&layers));
    assert!(sources.matches(&refs(&layers)));
    assert!(sources.matches(&[]));
}

#[test]
fn the_keys_read_each_member_as_a_scan_of_the_layers_does() {
    let layers = layers();
    let layout = wide();
    let sources = Sources::capture(&layout, &refs(&layers));
    let layers = refs(&layers);
    let names = layout
        .members
        .iter()
        .chain(layout.structs.iter().flat_map(|s| &s.members))
        .map(|member| member.name.resolve(&[]).ok());
    let read: Vec<_> = sources.keys().readings(&layers).collect();
    assert_eq!(read.len(), names.clone().count());
    for (found, name) in read.into_iter().zip(names) {
        let expected = name.and_then(|name| lookup(&layers, name));
        assert!(same_reading(found, expected), "{name:?}");
    }
}

/// The first value of `name` by scanning each layer's entries, independent of the lookup path.
fn scanned(layers: &[&PropertySet], name: &str) -> Option<PropertyValue> {
    layers.iter().find_map(|set| {
        set.iter()
            .find(|(held, _)| *held == name)
            .map(|(_, value)| value.clone())
    })
}

fn names_of(layout: &BufferLayout) -> Vec<String> {
    layout
        .members
        .iter()
        .chain(layout.structs.iter().flat_map(|s| &s.members))
        .filter_map(|member| member.name.resolve(&[]).ok().map(str::to_owned))
        .collect()
}

#[test]
fn the_check_agrees_with_a_scan_of_every_layer_as_the_layers_change() {
    let layout = wide();
    let names = names_of(&layout);
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 40).unwrap()
    };
    let mut layers = layers().to_vec();
    let mut outcomes = [0_usize; 2];
    for _ in 0..800 {
        let base = refs(&layers);
        let sources = Sources::capture(&layout, &base);
        let retained: Vec<_> = names.iter().map(|name| scanned(&base, name)).collect();
        assert!(sources.matches(&base));
        for _ in 0..=next() % 2 {
            let (layer, name) = (next() % layers.len(), &names[next() % names.len()]);
            match next() % 4 {
                0 => layers[layer].set(name, vector(-0.0)),
                1 => layers[layer].set(name, vector(f32::from(u8::try_from(next() % 5).unwrap()))),
                2 => layers.swap(layer, next() % 4),
                _ => {}
            }
        }
        let now = refs(&layers);
        let expected = names
            .iter()
            .zip(&retained)
            .all(|(name, held)| same_reading(scanned(&now, name).as_ref(), held.as_ref()));
        assert_eq!(sources.matches(&now), expected);
        assert_eq!(
            sources.matches(&now),
            expected,
            "a second check agrees with the first"
        );
        outcomes[usize::from(expected)] += 1;
    }
    assert!(
        outcomes.iter().all(|count| *count > 50),
        "both outcomes occur: {outcomes:?}"
    );
}

/// One set holding, for each name, the first value among the layers.
fn flattened(layers: &[&PropertySet]) -> PropertySet {
    let mut flat = PropertySet::new();
    for layer in layers.iter().rev() {
        for (name, value) in layer.iter() {
            flat.set(name, value.clone());
        }
    }
    flat
}

fn packing_layers() -> [PropertySet; 3] {
    let mut material = PropertySet::new();
    material.set("_Color", vector(2.0));
    material.set(
        "_Weights",
        PropertyValue::VectorArray(vec![[1.0; 4], [2.0; 4], [3.0; 4]]),
    );
    material.set(
        "_ItemWeight",
        PropertyValue::VectorArray(vec![[4.0; 4], [5.0; 4]]),
    );
    let mut view = PropertySet::new();
    view.set(
        "unity_ObjectToWorld",
        PropertyValue::Matrix(std::array::from_fn(|i| f32::from(u8::try_from(i).unwrap()))),
    );
    view.set(
        "_ItemSlot",
        PropertyValue::IntVectorArray(vec![[1, 2, 3, 4], [5, 6, 7, 8]]),
    );
    view.set("_Id", PropertyValue::Int(9));
    let mut globals = PropertySet::new();
    globals.set("_Color", vector(-1.0));
    globals.set("_Scalar", PropertyValue::Float(0.5));
    globals.set("_Id", PropertyValue::Int(0));
    globals.set("_Filler", vector(0.0));
    [material, view, globals]
}

#[test]
fn packing_through_the_layers_gives_the_bytes_of_one_set_holding_the_first_values() {
    let layers = packing_layers();
    let layers = refs(&layers);
    let single = flattened(&layers);
    for layout in [flat(), structured()] {
        let through_layers = pack_layout(&layout, &[], &layers, 0).unwrap();
        let through_one = pack_layout(&layout, &[], &[&single], 0).unwrap();
        assert!(through_layers.missing.is_empty());
        assert!(through_layers.bytes.iter().any(|byte| *byte != 0));
        assert_eq!(through_layers.bytes, through_one.bytes);
    }
}

#[test]
fn a_block_captured_for_a_packed_buffer_is_accepted_only_while_its_bytes_would_not_change() {
    let mut layers = packing_layers();
    let sources = Sources::capture(&flat(), &refs(&layers));
    let before = pack_layout(&flat(), &[], &refs(&layers), 0).unwrap().bytes;
    layers[2].set("_Filler", vector(4.0));
    assert!(sources.matches(&refs(&layers)));
    assert_eq!(
        pack_layout(&flat(), &[], &refs(&layers), 0).unwrap().bytes,
        before
    );
    layers[0].set("_Color", vector(4.0));
    assert!(!sources.matches(&refs(&layers)));
    assert_ne!(
        pack_layout(&flat(), &[], &refs(&layers), 0).unwrap().bytes,
        before
    );
}

/// 42 members read from eight layers of 2 to 300 names, as an Old World block is.
fn busy() -> (BufferLayout, Vec<PropertySet>) {
    let sizes = [2, 6, 40, 4, 20, 8, 300, 6];
    let mut layers: Vec<PropertySet> = sizes
        .iter()
        .enumerate()
        .map(|(at, size)| {
            let mut set = PropertySet::new();
            for i in 0..*size {
                set.set(&format!("_Filler{at}_{i}"), vector(0.0));
            }
            set
        })
        .collect();
    let mut layout = flat();
    layout.members.clear();
    for i in 0..42_i32 {
        let name = format!("_Member{i}");
        layout
            .members
            .push(named(&name, Kind::Float, VECTOR, 0, 16 * i));
        // Most members come from the later layers, a few from the draw's.
        layers[[6, 4, 2, 6, 3, 1][usize::try_from(i).unwrap() % 6]].set(&name, vector(0.0));
    }
    (layout, layers)
}

/// The check as it was: every member found by a string search of each layer in turn.
fn searched(
    layout: &BufferLayout,
    sources: &[Option<PropertyValue>],
    layers: &[&PropertySet],
) -> bool {
    layout.members.iter().zip(sources).all(|(member, held)| {
        let found = member
            .name
            .resolve(&[])
            .ok()
            .and_then(|name| layers.iter().find_map(|set| set.get(name)));
        same_reading(found, held.as_ref())
    })
}

/// Nanoseconds per check of `check` over the layer lists in turn.
fn nanos_per_check(
    variants: &[Vec<&PropertySet>],
    check: impl Fn(&[&PropertySet]) -> bool,
) -> u128 {
    const CHECKS: u32 = 20_000;
    let start = std::time::Instant::now();
    for i in 0..usize::try_from(CHECKS).unwrap() {
        std::hint::black_box(check(&variants[i % variants.len()]));
    }
    start.elapsed().as_nanos() / u128::from(CHECKS)
}

/// Copies of the layers in which the draw's layer has a stamp of its own each time, as a layer
/// rebuilt for each draw has.
fn with_rebuilt_draw_layer<'a>(
    base: &[&'a PropertySet],
    rebuilt: &'a [PropertySet],
) -> Vec<Vec<&'a PropertySet>> {
    rebuilt
        .iter()
        .map(|draw| {
            std::iter::once(draw)
                .chain(base.iter().skip(1).copied())
                .collect()
        })
        .collect()
}

#[test]
#[ignore = "timing, run by hand with --nocapture"]
fn time_the_reuse_check() {
    let (layout, layers) = busy();
    let base = refs(&layers);
    let sources = Sources::capture(&layout, &base);
    let held: Vec<_> = names_of(&layout)
        .iter()
        .map(|name| lookup(&base, name).cloned())
        .collect();
    let rebuilt: Vec<PropertySet> = (0..8)
        .map(|_| {
            let mut copy = layers[0].clone();
            copy.set("_Filler0_0", vector(0.0));
            copy
        })
        .collect();
    let cases = [
        ("every layer unchanged", vec![base.clone(); 8]),
        (
            "one layer rebuilt each time",
            with_rebuilt_draw_layer(&base, &rebuilt),
        ),
    ];
    for (label, variants) in &cases {
        let before = nanos_per_check(variants, |layers| searched(&layout, &held, layers));
        let after = nanos_per_check(variants, |layers| sources.matches(layers));
        println!("{label}: {before} ns per check before, {after} ns after");
    }
}
