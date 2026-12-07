//! Resource sidecar encoding. The decoded tree owns the strings and layout order.
use std::{
    fmt::Display,
    io::{self, Write},
};

use worldrunner_unity_serialized::script_data::Value;

use super::{
    FloatText, REFERENCES, ScriptFields,
    stream_references::{Branches, Discovery, Resolution},
};
use worldrunner_unity_serialized::object::PPtr;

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
    Encoder {
        out,
        order: Vec::new(),
    }
    .fields(fields, &references)
}

struct Encoder<'w, 'layout, W> {
    out: &'w mut W,
    // One stack of indices reused by every record, including array elements.
    order: Vec<(&'layout str, usize)>,
}

impl<'layout, W: Write> Encoder<'_, 'layout, W> {
    fn fields(
        &mut self,
        fields: &ScriptFields<&'layout str>,
        references: &Branches<'_, 'layout>,
    ) -> io::Result<()> {
        let start = self.order.len();
        self.order.extend(
            fields
                .iter()
                .enumerate()
                .filter_map(|(i, (name, _))| (*name != REFERENCES).then_some((*name, i))),
        );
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
        value: &Value<&'layout str>,
        resolved: Option<&Resolution<'_, 'layout>>,
    ) -> io::Result<()> {
        match value {
            Value::Struct(fields) => self.fields(fields, Branches::of(resolved)),
            Value::Array(items) => self.array(items, Branches::of(resolved)),
            Value::String(text) => self.json(text.as_str()),
            Value::Bool(flag) => self.out.write_all(if *flag { b"\"1\"" } else { b"\"0\"" }),
            Value::Int(n) => write!(self.out, "\"{n}\""),
            Value::UInt(n) => write!(self.out, "\"{n}\""),
            Value::Float(n) => write!(self.out, "\"{}\"", FloatText(*n)),
            Value::Object(_) | Value::Reference(_) => self.reference(resolved),
        }
    }

    fn array(
        &mut self,
        items: &[Value<&'layout str>],
        references: &Branches<'_, 'layout>,
    ) -> io::Result<()> {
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

    fn reference(&mut self, resolved: Option<&Resolution<'_, 'layout>>) -> io::Result<()> {
        match resolved {
            Some(Resolution::Asset(index)) => {
                self.out.write_all(b"{\"$asset\":")?;
                self.json(index)?;
                self.out.write_all(b"}")
            }
            Some(Resolution::Managed(entry, refs)) => {
                self.out.write_all(b"{\"$managed\":{\"assembly\":")?;
                self.json(entry.assembly)?;
                self.out.write_all(b",\"class\":")?;
                self.json(&entry.class)?;
                self.out.write_all(b",\"fields\":")?;
                self.fields(entry.data, refs)?;
                self.out.write_all(b"}}")
            }
            _ => self.out.write_all(b"null"),
        }
    }

    fn json(&mut self, value: &(impl serde::Serialize + ?Sized)) -> io::Result<()> {
        serde_json::to_writer(&mut *self.out, value).map_err(io::Error::from)
    }
}

#[cfg(test)]
mod tests;
