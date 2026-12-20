use std::sync::Arc;

use worldrunner_unity_serialized::{
    SerializedError,
    object::PPtr,
    script_builtin::Builtin,
    script_data::{
        FieldType, MAX_CLASS_DEPTH, MAX_NESTING, Primitive, REFERENCES, ScriptField, ScriptLayouts,
        ScriptType, Value, read_script, read_script_borrowed,
    },
};

/// Little-endian object bytes, built field by field.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u8(mut self, value: u8) -> Self {
        self.0.push(value);
        self
    }
    fn i32(mut self, value: i32) -> Self {
        self.0.extend(value.to_le_bytes());
        self
    }
    fn u32(mut self, value: u32) -> Self {
        self.0.extend(value.to_le_bytes());
        self
    }
    fn i64(mut self, value: i64) -> Self {
        self.0.extend(value.to_le_bytes());
        self
    }
    fn f32(mut self, value: f32) -> Self {
        self.0.extend(value.to_le_bytes());
        self
    }
    fn align(mut self) -> Self {
        while !self.0.len().is_multiple_of(4) {
            self.0.push(0);
        }
        self
    }
    fn string(self, text: &str) -> Self {
        let mut this = self.i32(i32::try_from(text.len()).unwrap());
        this.0.extend(text.as_bytes());
        this.align()
    }
}

fn field(name: &str, ty: FieldType) -> ScriptField {
    ScriptField {
        name: name.to_owned(),
        ty,
    }
}

fn class(key: &str, fields: Vec<ScriptField>) -> ScriptType {
    ScriptType {
        key: key.to_owned(),
        value_type: false,
        fields,
    }
}

const PRIM: fn(Primitive) -> FieldType = FieldType::Primitive;

/// Eight bytes of header stand in for the `MonoBehaviour` fields before the script's.
const HEADER: usize = 8;

fn read(bytes: Bytes, layouts: &ScriptLayouts) -> Result<Vec<(Arc<str>, Value)>, SerializedError> {
    let mut object = vec![0xEE; HEADER];
    object.extend(bytes.0);
    read_script(&object, HEADER, false, layouts, 0)
}

fn names(fields: &[(Arc<str>, Value)]) -> Vec<&str> {
    fields.iter().map(|(name, _)| name.as_ref()).collect()
}

#[test]
fn aligns_after_narrow_fields_strings_and_arrays_but_not_array_elements() {
    let layouts = ScriptLayouts::new(vec![class(
        "Game:Script",
        vec![
            field("flag", PRIM(Primitive::Bool)),
            field("count", PRIM(Primitive::I32)),
            field("bytes", FieldType::Array(Box::new(PRIM(Primitive::U8)))),
            field("name", PRIM(Primitive::String)),
            field("small", PRIM(Primitive::I16)),
            field(
                "target",
                FieldType::Object("UnityEngine.GameObject".to_owned()),
            ),
        ],
    )]);
    let bytes = Bytes::default()
        .u8(1)
        .align()
        .i32(-5)
        .i32(3)
        .u8(7)
        .u8(8)
        .u8(9)
        .align()
        .string("ab")
        .u8(0xFE)
        .u8(0xFF)
        .align()
        .i32(2)
        .i64(42);
    let fields = read(bytes, &layouts).unwrap();
    assert_eq!(
        fields,
        [
            (Arc::<str>::from("flag"), Value::Bool(true)),
            (Arc::<str>::from("count"), Value::Int(-5)),
            (
                Arc::<str>::from("bytes"),
                Value::Array(vec![Value::UInt(7), Value::UInt(8), Value::UInt(9)])
            ),
            (Arc::<str>::from("name"), Value::String("ab".to_owned())),
            (Arc::<str>::from("small"), Value::Int(-2)),
            (
                Arc::<str>::from("target"),
                Value::Object(PPtr {
                    file_id: 2,
                    path_id: 42
                })
            ),
        ]
    );
}

#[test]
fn reads_builtins_with_their_native_layouts() {
    let layouts = ScriptLayouts::new(vec![class(
        "Game:Script",
        vec![
            field("position", FieldType::Builtin(Builtin::Vector3)),
            field("tint", FieldType::Builtin(Builtin::Color32)),
            field("curve", FieldType::Builtin(Builtin::AnimationCurve)),
            field("gradient", FieldType::Builtin(Builtin::Gradient)),
            field("after", PRIM(Primitive::I32)),
        ],
    )]);
    let mut bytes = Bytes::default()
        .f32(1.0)
        .f32(2.0)
        .f32(3.0)
        .u32(0xFF00_FF00)
        .i32(1);
    for value in [0.0, 1.0, 0.5, -0.5] {
        bytes = bytes.f32(value);
    }
    bytes = bytes.i32(0).f32(0.25).f32(0.75).i32(2).i32(2).i32(4);
    // A gradient: eight colours, sixteen key times, mode, colour space and two key counts.
    for _ in 0..32 {
        bytes = bytes.f32(0.5);
    }
    for _ in 0..8 {
        bytes = bytes.i32(0);
    }
    bytes = bytes.u8(1).u8(0xFF).u8(2).u8(3).i32(77);
    let fields = read(bytes, &layouts).unwrap();
    let Value::Struct(position) = &fields[0].1 else {
        panic!("a Vector3 is a struct")
    };
    assert_eq!(names(position), ["x", "y", "z"]);
    assert_eq!(position[2].1, Value::Float(3.0));
    let Value::Struct(curve) = &fields[2].1 else {
        panic!("a curve is a struct")
    };
    assert_eq!(
        names(curve),
        [
            "m_Curve",
            "m_PreInfinity",
            "m_PostInfinity",
            "m_RotationOrder"
        ]
    );
    let Value::Struct(gradient) = &fields[3].1 else {
        panic!("a gradient is a struct")
    };
    assert_eq!(gradient.last().unwrap().1, Value::UInt(3));
    assert_eq!(fields[4].1, Value::Int(77));
}

/// A class that holds a list of itself: each level has a name and its children.
fn tree() -> ScriptLayouts {
    ScriptLayouts::new(vec![class(
        "Game:Node",
        vec![
            field("name", PRIM(Primitive::String)),
            field(
                "children",
                FieldType::Array(Box::new(FieldType::Composite(0))),
            ),
        ],
    )])
}

#[test]
fn stops_nested_classes_at_unitys_depth_limit() {
    let mut bytes = Bytes::default();
    // The script and the classes up to the limit hold one child each; the class past the
    // limit has no list.
    for level in 0..=MAX_CLASS_DEPTH {
        bytes = bytes.string(&level.to_string()).i32(1);
    }
    bytes = bytes.string("last");
    let mut fields = read(bytes, &tree()).unwrap();
    let mut levels = 1;
    while let Some((_, Value::Array(children))) =
        fields.iter().find(|(name, _)| name.as_ref() == "children")
    {
        let Value::Struct(child) = &children[0] else {
            panic!("a child is a struct")
        };
        fields = child.clone();
        levels += 1;
    }
    assert_eq!(levels, MAX_CLASS_DEPTH + 2);
    assert_eq!(
        fields,
        [(Arc::<str>::from("name"), Value::String("last".to_owned()))]
    );
}

#[test]
fn rejects_structs_nested_past_the_nesting_limit() {
    let mut layouts = tree();
    layouts.types[0].value_type = true;
    let layouts = ScriptLayouts::new(layouts.types);
    let mut bytes = Bytes::default();
    for _ in 0..=MAX_NESTING {
        bytes = bytes.string("").i32(1);
    }
    assert!(matches!(
        read(bytes, &layouts),
        Err(SerializedError::UnsupportedScriptField { field_type }) if field_type.contains("nested more than")
    ));
}

#[test]
fn reads_the_reference_registry_after_the_fields() {
    let layouts = ScriptLayouts::new(vec![
        class(
            "Game:Script",
            vec![field(
                "shapes",
                FieldType::Array(Box::new(FieldType::Reference("IShape".to_owned()))),
            )],
        ),
        class(
            "Game:Shapes.Circle",
            vec![field("radius", PRIM(Primitive::F32))],
        ),
    ]);
    let bytes = Bytes::default()
        .i32(2)
        .i64(7)
        .i64(-2)
        .i32(2)
        .i32(2)
        .i64(7)
        .string("Circle")
        .string("Shapes")
        .string("Game")
        .f32(1.5)
        .i64(-2)
        .string("")
        .string("")
        .string("");
    let fields = read(bytes, &layouts).unwrap();
    assert_eq!(names(&fields), ["shapes", REFERENCES]);
    assert_eq!(
        fields[0].1,
        Value::Array(vec![Value::Reference(7), Value::Reference(-2)])
    );
    let Value::Array(entries) = &fields[1].1 else {
        panic!("the registry is an array")
    };
    let Value::Struct(circle) = &entries[0] else {
        panic!("an entry is a struct")
    };
    assert_eq!(
        circle.last().unwrap().1,
        Value::Struct(vec![(Arc::<str>::from("radius"), Value::Float(1.5))])
    );
}

#[test]
fn rejects_data_the_layout_does_not_match() {
    let layouts = ScriptLayouts::new(vec![class(
        "Game:Script",
        vec![field("flag", PRIM(Primitive::Bool))],
    )]);
    assert!(matches!(
        read(Bytes::default().u8(1).align().i32(9), &layouts),
        Err(SerializedError::ScriptTrailingBytes {
            read: 4,
            size: 8,
            ..
        })
    ));
    assert!(matches!(
        read(Bytes::default().u8(2).align(), &layouts),
        Err(SerializedError::InvalidBool { value: 2, .. })
    ));
    assert!(matches!(
        read(Bytes::default().u8(1), &layouts),
        Err(SerializedError::Truncated { .. })
    ));
    let nested = ScriptLayouts::new(vec![class(
        "Game:Script",
        vec![field(
            "grid",
            FieldType::Array(Box::new(FieldType::Array(Box::new(PRIM(Primitive::I32))))),
        )],
    )]);
    assert!(matches!(
        read(Bytes::default().i32(0), &nested),
        Err(SerializedError::UnsupportedScriptField { .. })
    ));
}

#[test]
fn rejects_registries_it_cannot_read() {
    let layouts = ScriptLayouts::new(vec![class(
        "Game:Script",
        vec![field("shape", FieldType::Reference("IShape".to_owned()))],
    )]);
    let old = Bytes::default().i64(1).i32(1).i32(0);
    assert!(matches!(
        read(old, &layouts),
        Err(SerializedError::UnsupportedScriptField { field_type }) if field_type.contains("version 1")
    ));
    let null_with_class = Bytes::default()
        .i64(-2)
        .i32(2)
        .i32(1)
        .i64(-2)
        .string("Circle")
        .string("")
        .string("Game");
    assert!(matches!(
        read(null_with_class, &layouts),
        Err(SerializedError::UnsupportedScriptField { field_type }) if field_type.contains("entry -2")
    ));
    let unknown = Bytes::default()
        .i64(1)
        .i32(2)
        .i32(1)
        .i64(1)
        .string("Square")
        .string("")
        .string("Game");
    assert!(matches!(
        read(unknown, &layouts),
        Err(SerializedError::UnsupportedScriptField { field_type }) if field_type.contains("Game:Square")
    ));
}

fn nested_fields(fields: &[(Arc<str>, Value)]) -> Vec<(&str, &Value)> {
    fields
        .iter()
        .map(|(name, value)| (name.as_ref(), value))
        .collect()
}

/// An owned decode of a nested struct, registry entries and an array of
/// structs must match the borrowed decode in names and values, while the
/// repeated struct instances share one `Arc<str>` per layout field.
#[test]
fn owned_nested_registry_and_repeated_structs_match_borrowed_decode() {
    let layouts = ScriptLayouts::new(vec![
        class(
            "Game:Script",
            vec![
                field("label", PRIM(Primitive::String)),
                field(
                    "points",
                    FieldType::Array(Box::new(FieldType::Composite(1))),
                ),
                field(
                    "shapes",
                    FieldType::Array(Box::new(FieldType::Reference("IShape".to_owned()))),
                ),
            ],
        ),
        ScriptType {
            key: "Game:Point".to_owned(),
            value_type: true,
            fields: vec![
                field("x", PRIM(Primitive::F32)),
                field("y", PRIM(Primitive::F32)),
            ],
        },
        class(
            "Game:Shapes.Circle",
            vec![field("radius", PRIM(Primitive::F32))],
        ),
    ]);
    let bytes = Bytes::default()
        .string("home")
        .i32(2)
        .f32(1.0)
        .f32(2.0)
        .f32(3.0)
        .f32(4.0)
        .i32(1)
        .i64(7)
        .i32(2)
        .i32(1)
        .i64(7)
        .string("Circle")
        .string("Shapes")
        .string("Game")
        .f32(1.5);
    let mut object = vec![0xEE; HEADER];
    object.extend(bytes.0);
    let owned = read_script(&object, HEADER, false, &layouts, 0).unwrap();
    let borrowed = read_script_borrowed(&object, HEADER, false, &layouts, 0).unwrap();
    assert_eq!(text_fields(&owned), borrowed_text(&borrowed));
    assert_eq!(names(&owned), ["label", "points", "shapes", REFERENCES]);
    let Value::Array(points) = &owned[1].1 else {
        panic!("expected a list of points");
    };
    assert_eq!(points.len(), 2);
    let first: &Vec<(Arc<str>, Value)> = match &points[0] {
        Value::Struct(fields) => fields,
        _ => panic!("expected a composite point"),
    };
    let second: &Vec<(Arc<str>, Value)> = match &points[1] {
        Value::Struct(fields) => fields,
        _ => panic!("expected a composite point"),
    };
    assert_eq!(
        nested_fields(first),
        [("x", &Value::Float(1.0)), ("y", &Value::Float(2.0))]
    );
    assert_eq!(
        nested_fields(second),
        [("x", &Value::Float(3.0)), ("y", &Value::Float(4.0))]
    );
    assert!(Arc::ptr_eq(&first[0].0, &second[0].0));
    assert!(Arc::ptr_eq(&first[1].0, &second[1].0));
    let Value::Array(entries) = &owned[3].1 else {
        panic!("the registry is an array");
    };
    let Value::Struct(entry) = &entries[0] else {
        panic!("an entry is a struct");
    };
    let Value::Struct(circle) = &entry[4].1 else {
        panic!("entry data is a struct");
    };
    assert_eq!(circle[0].0.as_ref(), "radius");
    assert_eq!(circle[0].1, Value::Float(1.5));
}

/// An invalid count rejects the decode without materializing an unused
/// layout's names: the error is the same for owned and borrowed decodes,
/// and the layout stays unreferenced by either.
#[test]
fn invalid_count_rejects_owned_and_borrowed_decodes_the_same() {
    let layouts = ScriptLayouts::new(vec![
        class(
            "Game:Script",
            vec![field(
                "samples",
                FieldType::Array(Box::new(FieldType::Composite(1))),
            )],
        ),
        ScriptType {
            key: "Game:Sample".to_owned(),
            value_type: true,
            fields: vec![field("reading", PRIM(Primitive::U32))],
        },
        ScriptType {
            key: "Game:Unused".to_owned(),
            value_type: true,
            fields: vec![field("unused", PRIM(Primitive::U32))],
        },
    ]);
    let mut object = vec![0xEE; HEADER];
    object.extend(Bytes::default().i32(99).0);
    let owned = read_script(&object, HEADER, false, &layouts, 0);
    let borrowed = read_script_borrowed(&object, HEADER, false, &layouts, 0);
    assert!(matches!(owned, Err(SerializedError::InvalidCount { .. })));
    assert!(matches!(
        borrowed,
        Err(SerializedError::InvalidCount { .. })
    ));
}

fn text_fields(fields: &[(Arc<str>, Value)]) -> Vec<(String, Value<String>)> {
    fields
        .iter()
        .map(|(name, value)| (name.to_string(), text_value(value)))
        .collect()
}

fn text_value(value: &Value<Arc<str>>) -> Value<String> {
    match value {
        Value::Bool(flag) => Value::Bool(*flag),
        Value::Int(n) => Value::Int(*n),
        Value::UInt(n) => Value::UInt(*n),
        Value::Float(n) => Value::Float(*n),
        Value::String(text) => Value::String(text.clone()),
        Value::Object(pptr) => Value::Object(*pptr),
        Value::Array(items) => Value::Array(items.iter().map(text_value).collect()),
        Value::Struct(fields) => Value::Struct(text_fields(fields)),
        Value::Reference(id) => Value::Reference(*id),
    }
}

fn borrowed_text(fields: &[(&str, Value<&str>)]) -> Vec<(String, Value<String>)> {
    fields
        .iter()
        .map(|(name, value)| ((*name).to_string(), borrowed_text_value(value)))
        .collect()
}

fn borrowed_text_value(value: &Value<&str>) -> Value<String> {
    match value {
        Value::Bool(flag) => Value::Bool(*flag),
        Value::Int(n) => Value::Int(*n),
        Value::UInt(n) => Value::UInt(*n),
        Value::Float(n) => Value::Float(*n),
        Value::String(text) => Value::String(text.clone()),
        Value::Object(pptr) => Value::Object(*pptr),
        Value::Array(items) => Value::Array(items.iter().map(borrowed_text_value).collect()),
        Value::Struct(fields) => Value::Struct(borrowed_text(fields)),
        Value::Reference(id) => Value::Reference(*id),
    }
}

/// A struct array decoded with `read_script` shares one owned name per layout
/// field between all its elements, in the same order and with the same values
/// as the borrowed decode.
#[test]
fn owned_struct_array_shares_one_name_per_layout_field() {
    let layouts = ScriptLayouts::new(vec![
        class(
            "Game:Script",
            vec![field(
                "samples",
                FieldType::Array(Box::new(FieldType::Composite(1))),
            )],
        ),
        ScriptType {
            key: "Game:Sample".to_owned(),
            value_type: true,
            fields: vec![
                field("reading", PRIM(Primitive::U32)),
                field("label", PRIM(Primitive::String)),
            ],
        },
    ]);
    let mut bytes = Bytes::default().i32(3);
    for (value, text) in [(25_u32, "a"), (26, "bb"), (27, "ccc")] {
        bytes = bytes.u32(value).string(text);
    }
    let mut object = vec![0xEE; HEADER];
    object.extend(bytes.0);
    let owned = read_script(&object, HEADER, false, &layouts, 0).unwrap();
    let borrowed = read_script_borrowed(&object, HEADER, false, &layouts, 0).unwrap();
    assert_eq!(text_fields(&owned), borrowed_text(&borrowed));
    let Value::Array(samples) = &owned[0].1 else {
        panic!("expected a list of samples")
    };
    assert_eq!(samples.len(), 3);
    for sample in samples {
        let Value::Struct(fields) = sample else {
            panic!("expected a composite sample")
        };
        assert_eq!(fields[0].0.as_ref(), "reading");
        assert_eq!(fields[1].0.as_ref(), "label");
    }
    // Every element shares the same two allocations: pointer identity, not
    // just equal text.
    let first: &Vec<(Arc<str>, Value)> = match &samples[0] {
        Value::Struct(fields) => fields,
        _ => panic!("expected a composite sample"),
    };
    for sample in &samples[1..] {
        let Value::Struct(fields) = sample else {
            panic!("expected a composite sample")
        };
        assert!(Arc::ptr_eq(&first[0].0, &fields[0].0));
        assert!(Arc::ptr_eq(&first[1].0, &fields[1].0));
    }
    // The name is the layout's text, not the String a per-instance decode made.
    assert_eq!(first[0].0.as_ref(), "reading");
}

#[test]
fn registry_entries_keep_five_names_in_order() {
    let layouts = ScriptLayouts::new(vec![
        class(
            "Game:Script",
            vec![field(
                "shapes",
                FieldType::Array(Box::new(FieldType::Reference("IShape".to_owned()))),
            )],
        ),
        class(
            "Game:Shapes.Circle",
            vec![field("radius", PRIM(Primitive::F32))],
        ),
    ]);
    let bytes = Bytes::default()
        .i32(1)
        .i64(7)
        .i32(2)
        .i32(1)
        .i64(7)
        .string("Circle")
        .string("Shapes")
        .string("Game")
        .f32(1.5);
    let fields = read(bytes, &layouts).unwrap();
    let Value::Array(entries) = &fields[1].1 else {
        panic!("the registry is an array")
    };
    let Value::Struct(entry) = &entries[0] else {
        panic!("an entry is a struct")
    };
    assert_eq!(
        entry
            .iter()
            .map(|(name, _)| name.as_ref())
            .collect::<Vec<_>>(),
        ["rid", "class", "namespace", "assembly", "data"]
    );
    assert_eq!(entry[0].1, Value::Int(7));
    assert_eq!(entry[1].1, Value::String("Circle".to_owned()));
    assert_eq!(entry[2].1, Value::String("Shapes".to_owned()));
    assert_eq!(entry[3].1, Value::String("Game".to_owned()));
}
