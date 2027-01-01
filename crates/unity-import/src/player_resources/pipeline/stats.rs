//! Decoded-byte accounting for the pipeline's measurement report.

use super::Decoded;
use crate::player_scripts::OwnedScriptData;
use worldrunner_unity_serialized::ClassId;

/// Heap bytes held by a decoded script tree, including allocated slots and owned string storage.
pub(super) fn script_decoded_bytes(data: &OwnedScriptData) -> u64 {
    use worldrunner_unity_serialized::script_data::Value;
    const ARC_HEADER: u64 = 2 * std::mem::size_of::<usize>() as u64;
    fn fields_bytes(
        fields: &[(std::sync::Arc<str>, Value<std::sync::Arc<str>>)],
        capacity: usize,
    ) -> u64 {
        capacity as u64
            * std::mem::size_of::<(std::sync::Arc<str>, Value<std::sync::Arc<str>>)>() as u64
            + fields
                .iter()
                .map(|(name, value)| name.len() as u64 + ARC_HEADER + value_bytes(value))
                .sum::<u64>()
    }
    fn value_bytes(value: &Value<std::sync::Arc<str>>) -> u64 {
        match value {
            Value::String(text) => text.capacity() as u64,
            Value::Array(items) => {
                items.capacity() as u64 * std::mem::size_of::<Value<std::sync::Arc<str>>>() as u64
                    + items.iter().map(value_bytes).sum::<u64>()
            }
            Value::Struct(fields) => fields_bytes(fields, fields.capacity()),
            _ => 0,
        }
    }
    data.name.capacity() as u64 + fields_bytes(&data.fields, data.fields.capacity())
}

/// The class of a result, for the peak-by-class measurement: a texture
/// carries its own class; the other classes are fixed by which payload
/// decoded.
pub(super) fn arrival_class(decoded: &Decoded) -> ArrivalClass {
    if decoded.mesh.is_ok() {
        return ArrivalClass::Mesh;
    }
    if let Ok(texture) = &decoded.texture {
        return match texture.class {
            ClassId::TEXTURE_2D => ArrivalClass::Texture2D,
            ClassId::TEXTURE_2D_ARRAY => ArrivalClass::Texture2DArray,
            ClassId::CUBEMAP => ArrivalClass::Cubemap,
            ClassId::TEXTURE_3D => ArrivalClass::Texture3D,
            _ => ArrivalClass::MonoBehaviour,
        };
    }
    if decoded.sprite.is_ok() {
        return ArrivalClass::Sprite;
    }
    ArrivalClass::MonoBehaviour
}

/// The classes the decode-ahead peak is measured by. Each texture class
/// gets its own peak; the other classes are singletons.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum ArrivalClass {
    Mesh,
    Texture2D,
    Texture2DArray,
    Cubemap,
    Texture3D,
    Sprite,
    MonoBehaviour,
}

impl ArrivalClass {
    fn name(self) -> &'static str {
        match self {
            ArrivalClass::Mesh => "Mesh",
            ArrivalClass::Texture2D => "Texture2D",
            ArrivalClass::Texture2DArray => "Texture2DArray",
            ArrivalClass::Cubemap => "Cubemap",
            ArrivalClass::Texture3D => "Texture3D",
            ArrivalClass::Sprite => "Sprite",
            ArrivalClass::MonoBehaviour => "MonoBehaviour",
        }
    }

    fn index(self) -> usize {
        match self {
            ArrivalClass::Mesh => 0,
            ArrivalClass::Texture2D => 1,
            ArrivalClass::Texture2DArray => 2,
            ArrivalClass::Cubemap => 3,
            ArrivalClass::Texture3D => 4,
            ArrivalClass::Sprite => 5,
            ArrivalClass::MonoBehaviour => 6,
        }
    }

    fn from_index(index: usize) -> ArrivalClass {
        match index {
            0 => ArrivalClass::Mesh,
            1 => ArrivalClass::Texture2D,
            2 => ArrivalClass::Texture2DArray,
            3 => ArrivalClass::Cubemap,
            4 => ArrivalClass::Texture3D,
            5 => ArrivalClass::Sprite,
            _ => ArrivalClass::MonoBehaviour,
        }
    }
}

/// The peak live decoded bytes ahead of the admitter, by class, and the
/// peak number of decodes in flight. Recorded on the admitter: a decode
/// counts from arrival in `pending` or direct receipt until `take`
/// consumes it.
#[derive(Default)]
pub(super) struct DecodeStats {
    pub(super) live: u64,
    pub(super) peak_live: u64,
    /// Peak live decoded bytes for each class, as the sum of that
    /// class's arrivals still live at its peak, indexed by `ArrivalClass`.
    pub(super) peak_by_class: [u64; 7],
    pub(super) live_by_class: [u64; 7],
    pub(super) peak_in_flight: usize,
}

impl DecodeStats {
    pub(super) fn note_arrival(
        &mut self,
        class: ArrivalClass,
        decoded_bytes: u64,
        in_flight: usize,
    ) {
        self.live = self.live.saturating_add(decoded_bytes);
        if self.live > self.peak_live {
            self.peak_live = self.live;
        }
        let index = class.index();
        self.live_by_class[index] = self.live_by_class[index].saturating_add(decoded_bytes);
        if self.live_by_class[index] > self.peak_by_class[index] {
            self.peak_by_class[index] = self.live_by_class[index];
        }
        if in_flight > self.peak_in_flight {
            self.peak_in_flight = in_flight;
        }
    }

    pub(super) fn note_consumed(&mut self, class: ArrivalClass, decoded_bytes: u64) {
        self.live = self.live.saturating_sub(decoded_bytes);
        let index = class.index();
        self.live_by_class[index] = self.live_by_class[index].saturating_sub(decoded_bytes);
    }

    /// The per-class peaks as the harness report builds them once, at the
    /// end: class names with a non-zero peak, sorted by class name so the
    /// report stays stable.
    pub(super) fn report_by_class(&self) -> std::collections::BTreeMap<&'static str, u64> {
        let mut report = std::collections::BTreeMap::new();
        for index in 0..self.peak_by_class.len() {
            let peak = self.peak_by_class[index];
            if peak > 0 {
                report.insert(ArrivalClass::from_index(index).name(), peak);
            }
        }
        report
    }
}
