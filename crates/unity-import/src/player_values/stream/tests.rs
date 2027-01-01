use super::{encode_fields, own_tree, write_fields, write_fields_owned};
use crate::player_values::{REFERENCES, stream_references::Branches};
use worldrunner_unity_serialized::{
    object::PPtr,
    script_data::{ScriptFields, Value},
};

fn asset(path_id: i64) -> Value<&'static str> {
    Value::Object(PPtr {
        file_id: 0,
        path_id,
    })
}

#[test]
fn compact_bytes_preserve_order_escaping_and_scalar_text() {
    let fields = vec![
        ("z", Value::Int(883)),
        ("é", Value::String("雪\n\r\t\u{0000}\\\"".into())),
        ("A\"", Value::UInt(u64::MAX)),
        ("z", Value::Bool(false)),
        (
            "array",
            Value::Array(vec![
                Value::Float(f64::from(0.1_f32)),
                Value::Float(f64::INFINITY),
                Value::Float(f64::NEG_INFINITY),
                Value::Float(f64::NAN),
                Value::Float(-0.0),
                Value::Float(0.0),
                Value::Int(i64::MIN),
                Value::Bool(true),
                asset(0),
            ]),
        ),
    ];
    let mut bytes = Vec::new();
    let mut notes = Vec::new();
    write_fields(
        &mut bytes,
        &"Owner",
        &fields,
        |_| panic!("null reference"),
        &mut notes,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        concat!(
            r#"{"A\"":"18446744073709551615","array":["0.10000000149011612","Infinity","-Infinity","NaN","-0","0","-9223372036854775808","1",null],"#,
            r#""z":"0","é":"雪\n\r\t\u0000\\\""}"#
        )
    );
    assert!(notes.is_empty());
}

#[test]
fn references_resolve_in_layout_order_including_discarded_fields() {
    let fields = vec![
        ("z", asset(37)),
        ("a", Value::Reference(7)),
        ("z", asset(32)),
        ("second", Value::Reference(7)),
        ("missing", Value::Reference(9)),
        ("null", Value::Reference(-2)),
        (
            REFERENCES,
            Value::Array(vec![Value::Struct(vec![
                ("rid", Value::Int(7)),
                ("class", Value::String("Node".into())),
                ("namespace", Value::String("Game".into())),
                ("assembly", Value::String("Example".into())),
                (
                    "data",
                    Value::Struct(vec![("next", Value::Reference(7)), ("asset", asset(55))]),
                ),
            ])]),
        ),
    ];
    let mut bytes = Vec::new();
    let mut seen = Vec::new();
    let mut notes = Vec::new();
    write_fields(
        &mut bytes,
        &"Owner",
        &fields,
        |pptr| {
            seen.push(pptr.path_id);
            if pptr.path_id == 32 {
                Err("not held".into())
            } else {
                Ok(seen.len())
            }
        },
        &mut notes,
    )
    .unwrap();
    assert_eq!(seen, [37, 55, 32, 55]);
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        concat!(
            r#"{"a":{"$managed":{"assembly":"Example","class":"Game.Node","fields":{"asset":{"$asset":2},"next":null}}},"#,
            r#""missing":null,"null":null,"second":{"$managed":{"assembly":"Example","class":"Game.Node","fields":{"asset":{"$asset":4},"next":null}}},"z":null}"#,
        )
    );
    assert_eq!(
        notes,
        [
            "Owner.a.next: [SerializeReference] value 7 contains itself",
            "Owner.z: not held",
            "Owner.second.next: [SerializeReference] value 7 contains itself",
            "Owner.missing: [SerializeReference] value 9 is not in the object's reference registry",
        ]
    );
}

#[test]
fn repeated_records_create_no_intermediate_json_backings() {
    let record = Value::Struct(vec![
        ("name", Value::String("sample".into())),
        ("n", Value::Int(42)),
    ]);
    let one = vec![("rows", Value::Array(vec![record.clone()]))];
    let fields = vec![("rows", Value::Array(vec![record; 512]))];
    let mut bytes = Vec::new();
    write_fields(
        &mut bytes,
        &"Owner",
        &fields,
        |_| unreachable!(),
        &mut Vec::new(),
    )
    .unwrap();
    let rows = [r#"{"n":"42","name":"sample"}"#; 512].join(",");
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        format!("{{\"rows\":[{rows}]}}")
    );
    assert_eq!(
        encode_allocations(&fields),
        encode_allocations(&one),
        "a record made an intermediate key, map or scalar backing"
    );
}

/// What the resource sink's encoder allocates for `fields`, which hold no references, when its
/// output already has room.
fn encode_allocations(fields: &ScriptFields<&str>) -> u64 {
    let owned = own_tree(fields);
    let references = Branches::default();
    let mut out = Vec::with_capacity(1 << 20);
    allocation_counter::measure(|| encode_fields(&mut out, &owned, &references).unwrap())
        .count_total
}

fn node(
    rid: i64,
    class: &'static str,
    data: Vec<(&'static str, Value<&'static str>)>,
) -> Value<&'static str> {
    Value::Struct(vec![
        ("rid", Value::Int(rid)),
        ("class", Value::String(class.into())),
        ("namespace", Value::String("Game".into())),
        ("assembly", Value::String("Example".into())),
        ("data", Value::Struct(data)),
    ])
}

/// Both discoveries on one tree: bytes and differences.
fn both(fields: &[(&'static str, Value<&'static str>)]) -> [(String, Vec<String>); 2] {
    let fields = fields.to_vec();
    let run = |owned: bool| {
        let (mut bytes, mut notes) = (Vec::new(), Vec::new());
        let mut next = 0;
        let resolve = |_| {
            next += 1;
            Ok(next)
        };
        if owned {
            write_fields_owned(&mut bytes, &"Owner", &fields, resolve, &mut notes).unwrap();
        } else {
            write_fields(&mut bytes, &"Owner", &fields, resolve, &mut notes).unwrap();
        }
        (String::from_utf8(bytes).unwrap(), notes)
    };
    [run(false), run(true)]
}

#[test]
fn owned_discovery_matches_borrowed_on_layout_order_and_cycles() {
    let [borrowed, owned] = both(&[
        ("z", asset(37)),
        ("a", Value::Reference(7)),
        ("second", Value::Reference(7)),
        ("missing", Value::Reference(9)),
        (
            REFERENCES,
            Value::Array(vec![node(
                7,
                "Node",
                vec![("next", Value::Reference(7)), ("asset", asset(55))],
            )]),
        ),
    ]);
    assert_eq!(owned, borrowed);
}

#[test]
fn a_repeated_registry_id_resolves_to_its_last_entry_in_both_discoveries() {
    let [borrowed, owned] = both(&[
        ("a", Value::Reference(7)),
        ("b", Value::Reference(8)),
        ("c", Value::Reference(7)),
        (
            REFERENCES,
            Value::Array(vec![
                node(7, "First", vec![("asset", asset(1))]),
                node(8, "Other", vec![("next", Value::Reference(7))]),
                node(7, "Last", vec![("asset", asset(2))]),
            ]),
        ),
    ]);
    assert!(borrowed.0.contains("Game.Last"), "{}", borrowed.0);
    assert!(!borrowed.0.contains("Game.First"), "{}", borrowed.0);
    assert_eq!(owned, borrowed);
}
