use super::*;
use crate::properties::PropertyValue;

fn inputs() -> SelectionInputs {
    let mut inputs = SelectionInputs::default();
    inputs.observe_state_name("_Cull");
    inputs.observe_state_name("_ZWrite");
    inputs
        .begin(&TextureTable::default(), UndeclaredTextures::default())
        .unwrap();
    inputs
}

fn layer(cull: f32, stand_in: &str) -> PropertyLayer {
    let mut layer = PropertyLayer::default();
    layer.values.set("_Cull", PropertyValue::Float(cull));
    layer.values.set("_Other", PropertyValue::Float(7.0));
    layer
        .stand_ins
        .insert("_MainTex".to_owned(), stand_in.to_owned());
    layer
}

fn id(inputs: &mut SelectionInputs, layer: &PropertyLayer) -> u64 {
    inputs
        .stamp(&[layer], false, None, &TextureTable::default())
        .unwrap()
        .layers[0]
}

#[test]
fn equal_layers_at_other_addresses_share_a_projection_across_builds() {
    let mut inputs = inputs();
    let first = id(&mut inputs, &layer(2.0, "grey"));
    let again = id(&mut inputs, &Box::new(layer(2.0, "grey")));
    assert_eq!(first, again);
    inputs
        .begin(&TextureTable::default(), UndeclaredTextures::default())
        .unwrap();
    assert_eq!(id(&mut inputs, &layer(2.0, "grey")), first);
}

#[test]
fn layers_that_differ_in_what_selection_reads_get_other_projections() {
    let mut inputs = inputs();
    let base = id(&mut inputs, &layer(2.0, "grey"));
    assert_ne!(id(&mut inputs, &layer(1.0, "grey")), base);
    assert_ne!(id(&mut inputs, &layer(2.0, "black")), base);
    let mut unread = layer(2.0, "grey");
    unread.values.set("_Other", PropertyValue::Float(8.0));
    assert_eq!(
        id(&mut inputs, &unread),
        base,
        "a value no state name reads"
    );
}

#[test]
fn a_projection_seen_before_builds_no_owned_key() {
    let mut inputs = inputs();
    id(&mut inputs, &layer(2.0, "grey"));
    assert_eq!(inputs.keys_built, 1);
    id(&mut inputs, &Box::new(layer(2.0, "grey")));
    inputs
        .begin(&TextureTable::default(), UndeclaredTextures::default())
        .unwrap();
    id(&mut inputs, &layer(2.0, "grey"));
    assert_eq!(inputs.keys_built, 1, "the same content was projected once");
}
