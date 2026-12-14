use super::{Outcome, Sink, View, text};
use worldrunner_world_simulation::graphics::{
    PropertyValue, ShaderProperties, TargetRef, TextureRef, TextureSlot,
};

#[repr(C)]
pub(super) struct Reference {
    pub id: u64,
    pub kind: u32,
}

impl From<&TextureRef> for Reference {
    fn from(value: &TextureRef) -> Self {
        let (kind, id) = match value {
            TextureRef::None => (0, 0),
            TextureRef::Asset(id) => (1, *id),
            TextureRef::Render(id) => (2, id.to_bits()),
            TextureRef::Global(_) => (3, 0),
            TextureRef::Temporary(id) => (4, u64::from(*id as u32)),
            TextureRef::Unsent => (5, 0),
        };
        Self { kind, id }
    }
}

impl From<&TargetRef> for Reference {
    fn from(value: &TargetRef) -> Self {
        let (kind, id) = match value {
            TargetRef::Render(id) => (0, id.to_bits()),
            TargetRef::Temporary(id) => (1, u64::from(*id as u32)),
            TargetRef::CameraTarget => (2, 0),
            TargetRef::None => (3, 0),
        };
        Self { kind, id }
    }
}

#[repr(C)]
struct Property {
    name: View<u8>,
    floats: View<f32>,
    resource: Reference,
    global_name: View<u8>,
    kind: u32,
    int: i32,
}

impl Property {
    fn new(name: &str, kind: u32, floats: &[f32]) -> Self {
        Self {
            name: text(name),
            floats: floats.into(),
            kind,
            resource: Reference { id: 0, kind: 0 },
            global_name: text(""),
            int: 0,
        }
    }
}

fn texture(name: &str, slot: &TextureSlot, sink: &Sink, row: u32) -> Outcome {
    let floats = [slot.scale[0], slot.scale[1], slot.offset[0], slot.offset[1]];
    let mut value = Property::new(name, 4, &floats);
    value.resource = (&slot.texture).into();
    if let TextureRef::Global(name) = &slot.texture {
        value.global_name = text(name);
    }
    sink.emit(row, &value)
}

pub(super) fn buffer(sink: &Sink, name: &str, id: u64) -> Outcome {
    let mut value = Property::new(name, 5, &[]);
    value.resource.id = id;
    sink.emit(105, &value)
}

pub(super) fn single(sink: &Sink, value: &PropertyValue) -> Outcome {
    let row = 105;
    let value = match value {
        PropertyValue::Float(name, value) => Property::new(name, 0, std::slice::from_ref(value)),
        PropertyValue::Int(name, value) => integer(name, *value),
        PropertyValue::Vector(name, value) => Property::new(name, 2, value),
        PropertyValue::Matrix(name, value) => Property::new(name, 3, value),
        PropertyValue::Texture(name, slot) => return texture(name, slot, sink, row),
        PropertyValue::VectorArray(name, value) => Property::new(name, 6, value.as_flattened()),
        PropertyValue::MatrixArray(name, value) => Property::new(name, 7, value.as_flattened()),
    };
    sink.emit(row, &value)
}

fn integer(name: &str, int: i32) -> Property {
    Property {
        int,
        ..Property::new(name, 1, &[])
    }
}

pub(super) fn arrays(sink: &Sink, values: &ShaderProperties, row: u32) -> Outcome {
    for (name, value) in &values.vector_arrays {
        sink.emit(row, &Property::new(name, 6, value.as_flattened()))?;
    }
    for (name, value) in &values.matrix_arrays {
        sink.emit(row, &Property::new(name, 7, value.as_flattened()))?;
    }
    Ok(())
}

pub(super) fn all(sink: &Sink, values: &ShaderProperties) -> Outcome {
    let row = 105;
    for (name, value) in &values.floats {
        sink.emit(row, &Property::new(name, 0, std::slice::from_ref(value)))?;
    }
    for (name, value) in &values.ints {
        sink.emit(row, &integer(name, *value))?;
    }
    for (name, value) in &values.vectors {
        sink.emit(row, &Property::new(name, 2, value))?;
    }
    for (name, value) in &values.matrices {
        sink.emit(row, &Property::new(name, 3, value))?;
    }
    for (name, slot) in &values.textures {
        texture(name, slot, sink, row)?;
    }
    arrays(sink, values, row)
}
