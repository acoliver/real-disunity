//! Resource sidecar encoding. The decoded tree owns the strings and layout order.
use std::{
    io::{self, Write},
    sync::Arc,
};

#[cfg(test)]
use std::fmt::Display;

use worldrunner_unity_serialized::script_data::Value;

#[cfg(test)]
fn own_tree(fields: &ScriptFields<&str>) -> ScriptFields<Arc<str>> {
    fields
        .iter()
        .map(|(name, value)| (Arc::<str>::from(*name), own_value(value)))
        .collect()
}

#[cfg(test)]
fn own_value(value: &Value<&str>) -> Value<Arc<str>> {
    match value {
        Value::Bool(flag) => Value::Bool(*flag),
        Value::Int(n) => Value::Int(*n),
        Value::UInt(n) => Value::UInt(*n),
        Value::Float(n) => Value::Float(*n),
        Value::String(text) => Value::String(text.clone()),
        Value::Object(pptr) => Value::Object(*pptr),
        Value::Array(items) => Value::Array(items.iter().map(own_value).collect()),
        Value::Struct(fields) => Value::Struct(own_tree(fields)),
        Value::Reference(id) => Value::Reference(*id),
    }
}

#[cfg(test)]
use super::stream_references::Discovery;
use super::{
    FloatText, REFERENCES, ScriptFields,
    stream_references::{Branches, Resolution},
};
#[cfg(test)]
use worldrunner_unity_serialized::object::PPtr;

#[cfg(test)]
pub(crate) fn write_fields(
    out: &mut impl Write,
    place: &dyn Display,
    fields: &ScriptFields<&str>,
    resolve: impl FnMut(PPtr) -> Result<usize, String>,
    differences: &mut Vec<String>,
) -> io::Result<()> {
    // Discovery must see even overwritten fields in layout order. Retain just the
    // reference outcomes; ordinary values stay in the decoded tree until emitted.
    let references = Discovery::new(resolve, differences).fields(place, fields);
    let owned = own_tree(fields);
    encode_fields(out, &owned, &references)
}

/// [`write_fields`] through the owned discovery the resource planner runs, so tests can hold
/// the two discoveries to the same output.
#[cfg(test)]
pub(crate) fn write_fields_owned(
    out: &mut impl Write,
    place: &dyn Display,
    fields: &ScriptFields<&str>,
    resolve: impl FnMut(PPtr) -> Result<usize, String>,
    differences: &mut Vec<String>,
) -> io::Result<()> {
    let owned = own_tree(fields);
    let references =
        super::stream_references::OwnedDiscovery::new(resolve, differences).fields(place, &owned);
    encode_fields(out, &owned, &references)
}

/// The encode half of [`write_fields`], given resolutions Discovery already made.
/// An encoder thread runs this from `(tree, resolutions)` handed over by the admitter,
/// so the tree stays alive until the bytes are written.
pub(crate) fn encode_fields(
    out: &mut impl Write,
    fields: &ScriptFields<Arc<str>>,
    references: &Branches,
) -> io::Result<()> {
    Encoder {
        out,
        order: Vec::new(),
    }
    .fields(fields, references)
}

struct Encoder<'w, 'f, W> {
    out: &'w mut W,
    // One stack of indices reused by every record, including array elements.
    order: Vec<(&'f str, usize)>,
}

impl<'f, W: Write> Encoder<'_, 'f, W> {
    fn fields(
        &mut self,
        fields: &'f ScriptFields<Arc<str>>,
        references: &'f Branches,
    ) -> io::Result<()> {
        let start = self.order.len();
        self.order
            .extend(fields.iter().enumerate().filter_map(|(i, (name, _))| {
                (name.as_ref() != REFERENCES).then_some((name.as_ref(), i))
            }));
        self.order[start..].sort_unstable();
        self.out.write_all(b"{")?;
        let end = self.order.len();
        let mut separator: &[u8] = b"";
        for at in start..end {
            let (name, index) = self.order[at];
            if at + 1 < end && self.order[at + 1].0 == name {
                continue;
            }
            if !separator.is_empty() {
                self.out.write_all(separator)?;
            }
            separator = b",";
            self.json(name)?;
            self.out.write_all(b":")?;
            self.value(&fields[index].1, references.get(index))?;
        }
        self.order.truncate(start);
        self.out.write_all(b"}")
    }

    fn value(
        &mut self,
        value: &'f Value<Arc<str>>,
        resolved: Option<&'f Resolution>,
    ) -> io::Result<()> {
        match value {
            Value::Struct(fields) => self.fields(fields, Branches::of(resolved)),
            Value::Array(items) => self.array(items, Branches::of(resolved)),
            Value::String(text) => self.json(text.as_str()),
            Value::Bool(flag) => self.out.write_all(if *flag { b"\"1\"" } else { b"\"0\"" }),
            Value::Int(n) => self.quoted_int(*n),
            Value::UInt(n) => self.quoted_uint(*n),
            Value::Float(n) => write!(self.out, "\"{}\"", FloatText(*n)),
            Value::Object(_) | Value::Reference(_) => self.reference(resolved),
        }
    }

    fn array(&mut self, items: &'f [Value<Arc<str>>], references: &'f Branches) -> io::Result<()> {
        let mut refs = references.iter().peekable();
        self.out.write_all(b"[")?;
        for (i, item) in items.iter().enumerate() {
            if i != 0 {
                self.out.write_all(b",")?;
            }
            let resolved = if refs.peek().is_some_and(|(at, _)| *at == i) {
                refs.next().map(|(_, resolution)| resolution)
            } else {
                None
            };
            self.value(item, resolved)?;
        }
        self.out.write_all(b"]")
    }

    fn reference(&mut self, resolved: Option<&'f Resolution>) -> io::Result<()> {
        match resolved {
            Some(Resolution::Asset(index)) => {
                self.out.write_all(b"{\"$asset\":")?;
                self.json(index)?;
                self.out.write_all(b"}")
            }
            Some(Resolution::Managed(entry, refs)) => {
                self.out.write_all(b"{\"$managed\":{\"assembly\":")?;
                self.json(&entry.assembly)?;
                self.out.write_all(b",\"class\":")?;
                self.json(&entry.class)?;
                self.out.write_all(b",\"fields\":")?;
                self.fields(&entry.data, refs)?;
                self.out.write_all(b"}}")
            }
            _ => self.out.write_all(b"null"),
        }
    }

    fn quoted_int(&mut self, n: i64) -> io::Result<()> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut value = n.unsigned_abs();
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.out.write_all(b"\"")?;
        if n < 0 {
            self.out.write_all(b"-")?;
        }
        self.out.write_all(&digits[at..])?;
        self.out.write_all(b"\"")
    }

    fn quoted_uint(&mut self, n: u64) -> io::Result<()> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut value = n;
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.out.write_all(b"\"")?;
        self.out.write_all(&digits[at..])?;
        self.out.write_all(b"\"")
    }

    fn json(&mut self, value: &(impl serde::Serialize + ?Sized)) -> io::Result<()> {
        serde_json::to_writer(&mut *self.out, value).map_err(io::Error::from)
    }
}

#[cfg(test)]
mod tests;
