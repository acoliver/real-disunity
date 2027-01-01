//! A script's serialized fields: the bytes after a `MonoBehaviour`'s header, read with a
//! layout of the script class. Players strip type trees, so the layout comes from the
//! script's assembly (Disunity.Engine's `ScriptLayouts`); this module applies Unity's
//! byte rules to it: alignment, the native layouts of builtin values, and the nesting limit.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{
    SerializedError,
    object::{ObjectReader, PPtr},
    script_builtin::{Builtin, read_builtin_with_names},
};

/// A number, `bool`, `char` or `string` field. Enums of up to 32 bits are their underlying
/// type; Unity does not serialize wider ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primitive {
    Bool,
    I8,
    U8,
    I16,
    U16,
    /// A UTF-16 code unit.
    Char,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    String,
}

impl Primitive {
    /// The primitive with Unity's type tree name, such as `int` or `unsigned int`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "bool" => Self::Bool,
            "SInt8" => Self::I8,
            "UInt8" => Self::U8,
            "SInt16" => Self::I16,
            "UInt16" => Self::U16,
            "char" => Self::Char,
            "int" => Self::I32,
            "unsigned int" => Self::U32,
            "SInt64" => Self::I64,
            "UInt64" => Self::U64,
            "float" => Self::F32,
            "double" => Self::F64,
            "string" => Self::String,
            _ => return None,
        })
    }

    /// Unity aligns to four bytes after a field narrower than four bytes, though not after
    /// each element of an array of them.
    fn narrow(self) -> bool {
        matches!(
            self,
            Self::Bool | Self::I8 | Self::U8 | Self::I16 | Self::U16 | Self::Char
        )
    }
}

/// How a field is serialized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldType {
    Primitive(Primitive),
    /// A reference to a `UnityEngine.Object` of the named class.
    Object(String),
    Builtin(Builtin),
    /// A `[Serializable]` class or struct: an index into [`ScriptLayouts::types`].
    Composite(usize),
    /// An array or `List<T>`.
    Array(Box<FieldType>),
    /// A `[SerializeReference]` field of the named declared type.
    Reference(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptField {
    pub name: String,
    pub ty: FieldType,
}

/// A class or struct's serialized fields, base classes first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptType {
    /// The defining assembly and full name, such as `Assembly-CSharp:Ns.Name`.
    pub key: String,
    pub value_type: bool,
    pub fields: Vec<ScriptField>,
}

/// The layouts of a player's script classes and the types their fields hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptLayouts {
    pub types: Vec<ScriptType>,
    index: HashMap<String, usize>,
}

impl ScriptLayouts {
    #[must_use]
    pub fn new(types: Vec<ScriptType>) -> Self {
        let index = types
            .iter()
            .enumerate()
            .map(|(i, ty)| (ty.key.clone(), i))
            .collect();
        Self { types, index }
    }

    /// The index of the layout with this key.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }

    /// Whether a type holds a `[SerializeReference]` field, directly or through the
    /// composites its fields hold. Objects of such a type end with a reference registry.
    #[must_use]
    pub fn has_references(&self, ty: usize) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![ty];
        while let Some(index) = pending.pop() {
            if !seen.insert(index) {
                continue;
            }
            for field in &self.types[index].fields {
                let mut ty = &field.ty;
                while let FieldType::Array(element) = ty {
                    ty = element;
                }
                match ty {
                    FieldType::Reference(_) => return true,
                    FieldType::Composite(nested) => pending.push(*nested),
                    _ => {}
                }
            }
        }
        false
    }
}

/// Fields in serialized order, with names owned, shared or borrowed from the layout.
pub type ScriptFields<Name = Arc<str>> = Vec<(Name, Value<Name>)>;

/// A decoded field value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value<Name = Arc<str>> {
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    String(String),
    Object(PPtr),
    Array(Vec<Value<Name>>),
    /// A composite or builtin value's fields, in order.
    Struct(ScriptFields<Name>),
    /// A `[SerializeReference]` value's ID in the object's reference registry.
    Reference(i64),
}

/// The name of the pseudo-field that holds an object's reference registry: one struct per
/// referenced value with its `rid`, `class`, `namespace`, `assembly` and `data`.
pub const REFERENCES: &str = "references";

/// The registry format Unity 2021.2 and later write.
const REGISTRY_VERSION: i32 = 2;

/// A `[Serializable]` class nested more than this many classes below the script keeps its
/// other fields but leaves out those that hold classes, directly or in an array. A class
/// holding a list of itself, or itself through another class, ends there. (A field of a
/// class's own type is not serialized at all; the layout leaves it out.)
pub const MAX_CLASS_DEPTH: usize = 10;

/// Values nested deeper than this, counting structs, which Unity does not limit, are taken
/// as malformed data, so a struct holding an array of itself cannot exhaust the stack.
pub const MAX_NESTING: usize = 64;

/// Reads the script fields of a `MonoBehaviour`, starting `start` bytes into its object
/// bytes, with the layout at `root`, sharing one owned copy of each layout name
/// between every instance of the type, so a large array of structs does not allocate
/// a name per element. The fields must use every remaining byte.
///
/// A type with `[SerializeReference]` fields is followed by the object's reference
/// registry, returned as the [`REFERENCES`] field. Unity 6000.3 writes registry version 2
/// there; other versions are rejected.
///
/// # Errors
/// Fails when the data ends early or bytes remain, when a value is malformed, or when the
/// registry is in another format or names a class without a layout.
pub fn read_script(
    object: &[u8],
    start: usize,
    big_endian: bool,
    layouts: &ScriptLayouts,
    root: usize,
) -> Result<ScriptFields<Arc<str>>, SerializedError> {
    read_script_with_names(object, start, big_endian, layouts, root)
}

/// Reads script fields as [`read_script`] does, borrowing names from the layout and
/// static native field names. Repeated values of one type reuse the same names.
///
/// # Errors
/// Fails for the same malformed data as [`read_script`].
pub fn read_script_borrowed<'l>(
    object: &[u8],
    start: usize,
    big_endian: bool,
    layouts: &'l ScriptLayouts,
    root: usize,
) -> Result<ScriptFields<&'l str>, SerializedError> {
    read_script_with_names(object, start, big_endian, layouts, root)
}

fn read_script_with_names<'l, Name: NameFrom<'l>>(
    object: &[u8],
    start: usize,
    big_endian: bool,
    layouts: &'l ScriptLayouts,
    root: usize,
) -> Result<ScriptFields<Name>, SerializedError> {
    let mut reader = ScriptReader {
        r: ObjectReader::at(object, start, big_endian),
        layouts,
        nesting: 0,
        names: Name::empty_table(),
    };
    let mut fields = reader.fields(root, 0)?;
    if layouts.has_references(root) {
        fields.push((Name::static_name(REFERENCES), reader.registry()?));
    }
    if reader.r.remaining() != 0 {
        return Err(SerializedError::ScriptTrailingBytes {
            script: layouts.types[root].key.clone(),
            read: reader.r.position() - start,
            size: object.len() - start,
        });
    }
    Ok(fields)
}

/// How a field name is materialized for a decode: borrowed from the layout,
/// or one shared owned copy per layout field, built lazily when a type is
/// first encountered. The shared copy is a single allocation per distinct
/// name, however many instances the layout is read for; layouts the decode
/// never encounters allocate no names at all.
pub(crate) trait NameFrom<'l> {
    /// The empty name table a decode starts with: no type materialized yet.
    fn empty_table() -> Vec<Vec<Self>>
    where
        Self: Sized;
    /// Whether `ty` has its shared names materialized in `table`. Borrowed
    /// decodes never materialize, so this is always `false` for them.
    fn is_materialized(table: &[Vec<Self>], ty: usize) -> bool
    where
        Self: Sized;
    /// Materialize one shared name per field of layout type `ty`, at the
    /// position indexed by the type's index in the layouts. The caller must
    /// only call this when the type is not yet materialized.
    fn materialize(table: &mut Vec<Vec<Self>>, layouts: &'l ScriptLayouts, ty: usize)
    where
        Self: Sized;
    /// The name at `field` of layout type `ty` from the shared table.
    fn shared(table: &[Vec<Self>], ty: usize, field: usize) -> Self
    where
        Self: Sized;
    /// The layout field's own name, for borrowed decodes.
    fn from_layout<'f>(field: &'f ScriptField) -> Self
    where
        Self: Sized,
        'f: 'l;
    /// A name that is not a layout field, such as a registry pseudo-field.
    fn static_name(name: &'static str) -> Self
    where
        Self: Sized;
}

impl<'l> NameFrom<'l> for &'l str {
    fn empty_table() -> Vec<Vec<Self>> {
        Vec::new()
    }
    fn is_materialized(_table: &[Vec<Self>], _ty: usize) -> bool {
        false
    }
    fn materialize(_table: &mut Vec<Vec<Self>>, _layouts: &'l ScriptLayouts, _ty: usize) {}
    fn shared(_table: &[Vec<Self>], _ty: usize, _field: usize) -> Self {
        unreachable!("borrowed names come from the layout field itself")
    }
    fn from_layout<'f>(field: &'f ScriptField) -> Self
    where
        'f: 'l,
    {
        &field.name
    }
    fn static_name(name: &'static str) -> Self {
        name
    }
}

impl<'l> NameFrom<'l> for Arc<str> {
    fn empty_table() -> Vec<Vec<Self>> {
        Vec::new()
    }
    fn is_materialized(table: &[Vec<Self>], ty: usize) -> bool {
        table.len() > ty && !table[ty].is_empty()
    }
    fn materialize(table: &mut Vec<Vec<Self>>, layouts: &'l ScriptLayouts, ty: usize) {
        while table.len() <= ty {
            table.push(Vec::new());
        }
        table[ty] = layouts.types[ty]
            .fields
            .iter()
            .map(|field| Arc::<str>::from(field.name.as_str()))
            .collect();
    }
    fn shared(table: &[Vec<Self>], ty: usize, field: usize) -> Self {
        Arc::clone(&table[ty][field])
    }
    fn from_layout<'f>(_field: &'f ScriptField) -> Self
    where
        'f: 'l,
    {
        unreachable!("owned decodes use the shared table")
    }
    fn static_name(name: &'static str) -> Self {
        Arc::from(name)
    }
}

struct ScriptReader<'a, 'l, Name> {
    r: ObjectReader<'a>,
    layouts: &'l ScriptLayouts,
    /// Composite values entered and not yet finished.
    nesting: usize,
    /// Shared names by layout type, materialized on first encounter for
    /// owned decodes; empty and never materialized for borrowed ones.
    names: Vec<Vec<Name>>,
}

impl<'l, Name: NameFrom<'l> + Sized> ScriptReader<'_, 'l, Name> {
    fn fields(&mut self, ty: usize, depth: usize) -> Result<ScriptFields<Name>, SerializedError> {
        let layout = &self.layouts.types[ty];
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return Err(SerializedError::UnsupportedScriptField {
                field_type: format!("{} nested more than {MAX_NESTING} values deep", layout.key),
            });
        }
        if !Name::is_materialized(&self.names, ty) {
            Name::materialize(&mut self.names, self.layouts, ty);
        }
        let mut values = Vec::with_capacity(layout.fields.len());
        for (index, field) in layout.fields.iter().enumerate() {
            if let Some(value) = self.field(&field.ty, depth)? {
                values.push((self.name(ty, index, field), value));
            }
        }
        self.nesting -= 1;
        Ok(values)
    }

    /// The name for a layout field: the shared copy for owned decodes, the
    /// layout's own string for borrowed ones. `fields` materializes the
    /// type before any of its field names are taken.
    fn name(&self, ty: usize, index: usize, field: &'l ScriptField) -> Name {
        if Name::is_materialized(&self.names, ty) {
            Name::shared(&self.names, ty, index)
        } else {
            // Borrowed decodes never materialize, so this branch is theirs;
            // the owned impl always materializes in `fields` first.
            Name::from_layout(field)
        }
    }

    /// A direct field of a class or struct; `None` when Unity's nesting limit leaves it out.
    fn field(
        &mut self,
        ty: &FieldType,
        depth: usize,
    ) -> Result<Option<Value<Name>>, SerializedError> {
        let mut held = ty;
        while let FieldType::Array(element) = held {
            held = element;
        }
        if let FieldType::Composite(index) = held
            && !self.layouts.types[*index].value_type
            && depth > MAX_CLASS_DEPTH
        {
            return Ok(None);
        }
        let value = self.value(ty, depth)?;
        if let FieldType::Primitive(primitive) = ty
            && primitive.narrow()
        {
            self.r.align()?;
        }
        Ok(Some(value))
    }

    /// A value without the alignment Unity adds after a direct field.
    fn value(&mut self, ty: &FieldType, depth: usize) -> Result<Value<Name>, SerializedError> {
        Ok(match ty {
            FieldType::Primitive(primitive) => self.primitive(*primitive)?,
            FieldType::Object(_) => Value::Object(self.r.pptr()?),
            FieldType::Builtin(builtin) => read_builtin_with_names(&mut self.r, *builtin)?,
            FieldType::Composite(index) => {
                let nested = depth + usize::from(!self.layouts.types[*index].value_type);
                Value::Struct(self.fields(*index, nested)?)
            }
            FieldType::Array(element) => self.array(element, depth)?,
            FieldType::Reference(_) => Value::Reference(self.r.i64()?),
        })
    }

    fn primitive(&mut self, primitive: Primitive) -> Result<Value<Name>, SerializedError> {
        let r = &mut self.r;
        Ok(match primitive {
            Primitive::Bool => Value::Bool(r.bool()?),
            Primitive::I8 => Value::Int(r.i8()?.into()),
            Primitive::U8 => Value::UInt(r.u8()?.into()),
            Primitive::I16 => Value::Int(r.i16()?.into()),
            Primitive::U16 | Primitive::Char => Value::UInt(r.u16()?.into()),
            Primitive::I32 => Value::Int(r.i32()?.into()),
            Primitive::U32 => Value::UInt(r.u32()?.into()),
            Primitive::I64 => Value::Int(r.i64()?),
            Primitive::U64 => Value::UInt(r.u64()?),
            Primitive::F32 => Value::Float(r.f32()?.into()),
            Primitive::F64 => Value::Float(r.f64()?),
            Primitive::String => Value::String(r.string()?),
        })
    }

    /// The registry of an object's `[SerializeReference]` values. Each entry names its class.
    /// An entry with a negative ID (-1 unknown, -2 null) or an empty class name has no data.
    fn registry(&mut self) -> Result<Value<Name>, SerializedError> {
        let version = self.r.i32()?;
        if version != REGISTRY_VERSION {
            return Err(SerializedError::UnsupportedScriptField {
                field_type: format!("a version {version} reference registry"),
            });
        }
        let count = self.count("referenced object")?;
        let mut entries = Vec::new();
        for _ in 0..count {
            entries.push(self.registry_entry()?);
        }
        self.r.align()?;
        Ok(Value::Array(entries))
    }

    fn registry_entry(&mut self) -> Result<Value<Name>, SerializedError> {
        let rid = self.r.i64()?;
        let class = self.r.string()?;
        let namespace = self.r.string()?;
        let assembly = self.r.string()?;
        let data = if rid < 0 || class.is_empty() {
            if rid < 0 && !class.is_empty() {
                return Err(SerializedError::UnsupportedScriptField {
                    field_type: format!("a registry entry {rid} that names class {class}"),
                });
            }
            Vec::new()
        } else {
            let name = if namespace.is_empty() {
                class.clone()
            } else {
                format!("{namespace}.{class}")
            };
            let key = format!("{assembly}:{name}");
            let ty = self
                .layouts
                .find(&key)
                .ok_or(SerializedError::UnsupportedScriptField {
                    field_type: format!("referenced class {key}, which has no layout"),
                })?;
            self.fields(ty, 0)?
        };
        Ok(Value::Struct(vec![
            (Name::static_name("rid"), Value::Int(rid)),
            (Name::static_name("class"), Value::String(class)),
            (Name::static_name("namespace"), Value::String(namespace)),
            (Name::static_name("assembly"), Value::String(assembly)),
            (Name::static_name("data"), Value::Struct(data)),
        ]))
    }

    /// An element count, which cannot exceed the bytes left.
    fn count(&mut self, what: &'static str) -> Result<usize, SerializedError> {
        let offset = self.r.position();
        let count = self.r.i32()?;
        usize::try_from(count)
            .ok()
            .filter(|&n| n <= self.r.remaining())
            .ok_or(SerializedError::InvalidCount {
                what,
                count,
                offset,
                remaining: self.r.remaining(),
            })
    }

    /// A count, the elements without per-element alignment, then alignment. An element that
    /// is an array is a nested collection, which Unity does not serialize.
    fn array(&mut self, element: &FieldType, depth: usize) -> Result<Value<Name>, SerializedError> {
        if matches!(element, FieldType::Array(_)) {
            return Err(SerializedError::UnsupportedScriptField {
                field_type: "an array of arrays".to_owned(),
            });
        }
        let count = self.count("script array element")?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(self.value(element, depth)?);
        }
        self.r.align()?;
        Ok(Value::Array(items))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_composite_fields_use_one_layout_name() {
        const COUNT: usize = 512;
        let layouts = ScriptLayouts::new(vec![
            ScriptType {
                key: "Example:Samples".to_owned(),
                value_type: false,
                fields: vec![ScriptField {
                    name: "samples".to_owned(),
                    ty: FieldType::Array(Box::new(FieldType::Composite(1))),
                }],
            },
            ScriptType {
                key: "Example:Sample".to_owned(),
                value_type: true,
                fields: vec![ScriptField {
                    name: "reading".to_owned(),
                    ty: FieldType::Primitive(Primitive::U32),
                }],
            },
        ]);
        let bytes: Vec<_> = std::iter::once(u32::try_from(COUNT).unwrap())
            .chain(std::iter::repeat_n(25, COUNT))
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut reader = ScriptReader {
            r: ObjectReader::new(&bytes, false),
            layouts: &layouts,
            nesting: 0,
            names: Vec::new(),
        };
        let fields: ScriptFields<&str> = reader.fields(0, 0).unwrap();
        assert_eq!(fields[0].0, "samples");
        let Value::Array(samples) = &fields[0].1 else {
            panic!("expected a list of samples");
        };
        assert_eq!(samples.len(), COUNT);
        let layout_name = layouts.types[1].fields[0].name.as_ptr();
        let mut copied_names = 0;
        for sample in samples {
            let Value::Struct(fields) = sample else {
                panic!("expected a composite sample");
            };
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].0, "reading");
            assert_eq!(fields[0].1, Value::UInt(25));
            copied_names += usize::from(fields[0].0.as_ptr() != layout_name);
        }
        assert_eq!(
            copied_names, 0,
            "each instance must reuse its layout's field name"
        );
    }

    #[test]
    fn owned_name_table_materializes_only_encountered_types() {
        let layouts = ScriptLayouts::new(vec![
            ScriptType {
                key: "Example:Script".to_owned(),
                value_type: false,
                fields: vec![ScriptField {
                    name: "samples".to_owned(),
                    ty: FieldType::Array(Box::new(FieldType::Composite(1))),
                }],
            },
            ScriptType {
                key: "Example:Sample".to_owned(),
                value_type: true,
                fields: vec![ScriptField {
                    name: "reading".to_owned(),
                    ty: FieldType::Primitive(Primitive::U32),
                }],
            },
            ScriptType {
                key: "Example:Unused".to_owned(),
                value_type: true,
                fields: vec![
                    ScriptField {
                        name: "unused_a".to_owned(),
                        ty: FieldType::Primitive(Primitive::U32),
                    },
                    ScriptField {
                        name: "unused_b".to_owned(),
                        ty: FieldType::Primitive(Primitive::U32),
                    },
                ],
            },
        ]);
        let bytes: Vec<_> = std::iter::once(2_u32)
            .chain(std::iter::repeat_n(25, 2))
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut reader = ScriptReader {
            r: ObjectReader::new(&bytes, false),
            layouts: &layouts,
            nesting: 0,
            names: Arc::<str>::empty_table(),
        };
        let fields: ScriptFields<Arc<str>> = reader.fields(0, 0).unwrap();
        // Only the root and the encountered Sample are materialized; the
        // unused layout gets no shared names at all.
        assert_eq!(
            reader.names.len(),
            2,
            "only encountered types may be materialized"
        );
        assert!(reader.names.get(2).is_none());
        assert_eq!(reader.names[1].len(), 1);
        let Value::Array(samples) = &fields[0].1 else {
            panic!("expected a list of samples");
        };
        assert_eq!(samples.len(), 2);
        let first: &Vec<(Arc<str>, Value)> = match &samples[0] {
            Value::Struct(fields) => fields,
            _ => panic!("expected a composite sample"),
        };
        let second: &Vec<(Arc<str>, Value)> = match &samples[1] {
            Value::Struct(fields) => fields,
            _ => panic!("expected a composite sample"),
        };
        assert_eq!(first[0].0.as_ref(), "reading");
        assert_eq!(first[0].1, Value::UInt(25));
        assert_eq!(second[0].1, Value::UInt(25));
        assert!(Arc::ptr_eq(&first[0].0, &second[0].0));
        assert!(Arc::ptr_eq(&first[0].0, &reader.names[1][0]));
    }
}
