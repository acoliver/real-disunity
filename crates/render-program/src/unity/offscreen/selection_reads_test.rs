use super::*;
use crate::layers::Layers;
use crate::unity::offscreen::frame::UndeclaredTextures;
use crate::unity::offscreen::selection_inputs::SelectionInputs;
use crate::unity::offscreen::textures::TextureTable;

const NAMES: [&str; 3] = ["_Cull", "_ZWrite", "_Blend"];

fn inputs() -> SelectionInputs {
    let mut inputs = SelectionInputs::default();
    for name in NAMES {
        inputs.observe_state_name(name);
    }
    inputs
        .begin(&TextureTable::default(), UndeclaredTextures::default())
        .unwrap();
    inputs
}

fn stamp(inputs: &mut SelectionInputs, layers: &[&PropertyLayer]) -> [u64; STAMPED_LAYERS] {
    *inputs
        .stamp(layers, false, None, &TextureTable::default())
        .unwrap()
        .layer_ids()
}

/// A stack of three layers, highest first, each setting the names whose bit is set in `mask`
/// with a value that depends on `seed`.
fn stack(masks: [u8; 3], seeds: [u8; 3]) -> [PropertyLayer; 3] {
    std::array::from_fn(|layer| {
        let mut values = PropertyLayer::default();
        for (bit, name) in (0u8..).zip(NAMES) {
            if masks[layer] & (1 << bit) != 0 {
                let value = f32::from(seeds[layer]) + f32::from(bit);
                values.values.set(name, PropertyValue::Float(value));
            }
        }
        values
    })
}

/// What the old check gave: the first value in the stack, compared by its bits.
fn by_name(read: &StateRead, layers: &[&PropertyLayer]) -> bool {
    same_reading(Layers::new(layers).value(&read.name), read.value.as_ref())
}

/// Every pair of stacks a draw can move between, from a fixed set of masks and seeds.
fn stacks() -> Vec<[PropertyLayer; 3]> {
    let mut stacks = Vec::new();
    for masks in [[0, 1, 7], [2, 0, 7], [7, 7, 7], [0, 0, 0], [1, 6, 1]] {
        for seeds in [[1, 2, 3], [1, 9, 3], [8, 2, 3]] {
            stacks.push(stack(masks, seeds));
        }
    }
    stacks
}

#[test]
fn reading_only_changed_layers_agrees_with_reading_every_layer() {
    let stacks = stacks();
    for first in &stacks {
        for second in &stacks {
            let mut inputs = inputs();
            let first: Vec<&PropertyLayer> = first.iter().collect();
            let second: Vec<&PropertyLayer> = second.iter().collect();
            let held = stamp(&mut inputs, &first);
            let now = stamp(&mut inputs, &second);
            for name in NAMES {
                let (read, _) = StateRead::read(name, &first, true);
                let stamps = StampedLayers {
                    held: &held,
                    now: &now,
                };
                let mut lookups = 0;
                assert_eq!(
                    read.matches(&second, Some(stamps), &mut lookups),
                    by_name(&read, &second),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn a_matched_read_follows_its_source_into_the_next_draw() {
    let mut inputs = inputs();
    // _Cull comes from the lowest layer, then a middle layer sets it to the same value, then the
    // lowest layer changes: the value still comes from the middle layer.
    let low = |seed: u8| stack([0, 0, 1], [0, 0, seed]);
    let first = low(3);
    let mut second = low(3);
    second[1].values.set("_Cull", PropertyValue::Float(3.0));
    let mut third = low(9);
    third[1].values.set("_Cull", PropertyValue::Float(3.0));
    let stacks: Vec<Vec<&PropertyLayer>> = [&first, &second, &third]
        .iter()
        .map(|stack| stack.iter().collect())
        .collect();
    let ids: Vec<_> = stacks
        .iter()
        .map(|stack| stamp(&mut inputs, stack))
        .collect();
    let (read, _) = StateRead::read("_Cull", &stacks[0], true);
    let mut lookups = 0;
    for step in 1..3 {
        let stamps = StampedLayers {
            held: &ids[step - 1],
            now: &ids[step],
        };
        assert!(
            read.matches(&stacks[step], Some(stamps), &mut lookups),
            "step {step}"
        );
        assert!(by_name(&read, &stacks[step]));
    }
}

#[test]
fn only_the_changed_layer_is_looked_up() {
    let mut inputs = inputs();
    let first = stack([1, 2, 7], [1, 2, 3]);
    let second = stack([1, 2, 7], [1, 5, 3]);
    let first: Vec<&PropertyLayer> = first.iter().collect();
    let second: Vec<&PropertyLayer> = second.iter().collect();
    let held = stamp(&mut inputs, &first);
    let now = stamp(&mut inputs, &second);
    let mut lookups = 0;
    for name in NAMES {
        let (read, _) = StateRead::read(name, &first, true);
        let stamps = StampedLayers {
            held: &held,
            now: &now,
        };
        read.matches(&second, Some(stamps), &mut lookups);
    }
    // _Cull comes from the unchanged top layer; _ZWrite reaches the changed middle layer, which
    // sets it; _Blend looks in the middle layer and then comes from the unchanged bottom one.
    assert_eq!(lookups, 2);
}

#[test]
fn a_name_the_stamp_did_not_cover_reads_every_layer() {
    let mut inputs = inputs();
    let mut first = stack([0, 0, 0], [0, 0, 0]);
    first[2].values.set("_Unstamped", PropertyValue::Float(1.0));
    let mut second = stack([0, 0, 0], [0, 0, 0]);
    second[2]
        .values
        .set("_Unstamped", PropertyValue::Float(2.0));
    let first: Vec<&PropertyLayer> = first.iter().collect();
    let second: Vec<&PropertyLayer> = second.iter().collect();
    let held = stamp(&mut inputs, &first);
    let now = stamp(&mut inputs, &second);
    assert_eq!(held, now, "the stamp does not see the name");
    let (read, _) = StateRead::read("_Unstamped", &first, false);
    let stamps = StampedLayers {
        held: &held,
        now: &now,
    };
    let mut lookups = 0;
    assert!(!read.matches(&second, Some(stamps), &mut lookups));
}
