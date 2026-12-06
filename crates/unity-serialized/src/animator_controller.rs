//! The layout of `AnimatorController` assets.
//!
//! The controller's value records name a parameter by hash, type and index into a typed
//! default array. Its string table resolves those hashes along with other names, such as layers.
//! State machines and other playback data are stepped over without keeping them. The layout
//! follows serialized player objects, which can omit type trees.

use std::collections::BTreeMap;

use crate::{
    ClassId, SerializedError,
    object::{Layout, ObjectReader, PPtr},
};

/// The name, ordered clip references and ordered parameters of a controller.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatorController {
    pub name: String,
    pub clips: Vec<PPtr>,
    pub parameters: Vec<ControllerParameter>,
}

/// A parameter and its stored name hash, interpreted as a signed 32-bit ID.
#[derive(Clone, Debug, PartialEq)]
pub struct ControllerParameter {
    pub name: String,
    pub name_hash: i32,
    pub default: ParameterDefault,
}

/// A parameter type and its authored default. Booleans and triggers share a default array.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParameterDefault {
    Float(f32),
    Int(i32),
    Bool(bool),
    Trigger(bool),
}

/// Steps over an array of fixed-size entries.
fn skip<const N: usize>(
    r: &mut ObjectReader<'_>,
    what: &'static str,
) -> Result<(), SerializedError> {
    r.array(what, N, |r| r.bytes::<N>().map(drop)).map(drop)
}

fn layer(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    // The state machine indexes and the body mask, then the skeleton mask's elements, then the
    // binding, blending mode, default weight and flags.
    r.bytes::<20>()?;
    skip::<8>(r, "skeleton mask element")?;
    r.bytes::<16>().map(drop)
}

fn transition(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    skip::<16>(r, "condition")?;
    // Destination, ids, durations, exit time and flags.
    r.bytes::<40>().map(drop)
}

fn selector_transition(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.bytes::<4>()?;
    skip::<16>(r, "condition")
}

fn selector(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.array("selector transition", 4, selector_transition)?;
    r.bytes::<8>().map(drop)
}

fn blend_tree_node(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.bytes::<12>()?;
    skip::<4>(r, "child index")?;
    skip::<4>(r, "threshold")?;
    skip::<8>(r, "child position")?;
    skip::<4>(r, "child magnitude")?;
    skip::<8>(r, "child pair vector")?;
    skip::<4>(r, "child pair magnitude")?;
    r.array("neighbor list", 4, |r| skip::<4>(r, "neighbor"))?;
    skip::<4>(r, "blend event")?;
    // The normalized flag, the clip index, the duration, the cycle offset and the mirror flag.
    r.bytes::<4>()?;
    r.bytes::<16>().map(drop)
}

fn state(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.array("transition", 4, transition)?;
    skip::<4>(r, "blend tree index")?;
    r.array("blend tree", 4, |r| {
        r.array("blend tree node", 4, blend_tree_node).map(drop)
    })?;
    // Eight ids, the speed and cycle offset, and four flags.
    r.bytes::<44>().map(drop)
}

fn state_machine(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.array("state", 4, state)?;
    r.array("any state transition", 4, transition)?;
    r.array("selector", 4, selector)?;
    r.bytes::<8>().map(drop)
}

struct Value {
    hash: i32,
    kind: i32,
    index: u32,
}

struct Defaults {
    floats: Vec<f32>,
    ints: Vec<i32>,
    bools: Vec<bool>,
}

impl Defaults {
    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        skip::<12>(r, "default position")?;
        skip::<16>(r, "default rotation")?;
        skip::<12>(r, "default scale")?;
        let floats = r.array("default float", 4, ObjectReader::f32)?;
        let ints = r.array("default integer", 4, ObjectReader::i32)?;
        let bools = r.array("default boolean", 1, ObjectReader::bool)?;
        let offset = r.position();
        let count = r.i32()?;
        if count != 0 {
            return Err(SerializedError::InvalidCount {
                what: "reserved array entry",
                count,
                offset,
                remaining: r.remaining(),
            });
        }
        Ok(Self {
            floats,
            ints,
            bools,
        })
    }

    fn of(&self, value: &Value) -> Result<ParameterDefault, SerializedError> {
        let index = value.index as usize;
        match value.kind {
            1 => self.floats.get(index).copied().map(ParameterDefault::Float),
            3 => self.ints.get(index).copied().map(ParameterDefault::Int),
            4 => self.bools.get(index).copied().map(ParameterDefault::Bool),
            9 => self
                .bools
                .get(index)
                .copied()
                .map(ParameterDefault::Trigger),
            kind => {
                return Err(SerializedError::InvalidEnum {
                    what: "animator parameter type",
                    value: kind,
                });
            }
        }
        .ok_or(SerializedError::InvalidAnimatorParameterDefault {
            name_hash: value.hash,
            index: value.index,
        })
    }
}

fn parameters(r: &mut ObjectReader<'_>) -> Result<Vec<ControllerParameter>, SerializedError> {
    let values = r.array("parameter value", 12, |r| {
        Ok(Value {
            hash: r.i32()?,
            kind: r.i32()?,
            index: r.u32()?,
        })
    })?;
    let defaults = Defaults::read(r)?;
    let names: BTreeMap<_, _> = r
        .array("name table entry", 8, |r| Ok((r.i32()?, r.string()?)))?
        .into_iter()
        .collect();
    values
        .into_iter()
        .map(|value| {
            let name =
                names
                    .get(&value.hash)
                    .ok_or(SerializedError::MissingAnimatorParameterName {
                        name_hash: value.hash,
                    })?;
            Ok(ControllerParameter {
                name: name.clone(),
                name_hash: value.hash,
                default: defaults.of(&value)?,
            })
        })
        .collect()
}

impl Layout for AnimatorController {
    const CLASS: ClassId = ClassId::ANIMATOR_CONTROLLER;

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let name = r.string()?;
        r.bytes::<4>()?;
        r.array("layer", 4, layer)?;
        r.array("state machine", 4, state_machine)?;
        let parameters = parameters(r)?;
        let clips = r.pptrs("clip")?;
        r.array("state machine behaviour range", 16, |r| {
            r.bytes::<16>().map(drop)
        })?;
        skip::<4>(r, "state machine behaviour index")?;
        r.pptrs("state machine behaviour")?;
        r.bool()?;
        r.align()?;
        Ok(Self {
            name,
            clips,
            parameters,
        })
    }
}
