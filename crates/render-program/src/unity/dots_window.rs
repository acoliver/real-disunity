//! The player shader declares the readable DOTS array. Guard its SPIR-V loads before naga
//! translates them so that no backend's out-of-bounds policy can affect the result.

mod loads;

use std::borrow::Cow;
use std::collections::HashMap;

use rspirv::binary::Assemble;
use rspirv::dr::{Instruction, Module, Operand};
use rspirv::spirv::{Decoration, Op};
use worldrunner_unity_serialized::shader_parameters::ResourceKind;

use crate::module::ModuleError;
use crate::spirv::id;

use super::module::{StageModule, StageParameters};

pub(super) const INSTANCE_DATA: &str = "unity_DOTSInstanceData";

/// Find the named slot in the imported parameter table, which survives stripped SPIR-V names.
/// Authoring the block as a uniform still supplies it from the batch, not the material constants.
pub(super) fn binding(
    module: &StageModule,
    parameters: &mut StageParameters,
) -> Option<naga::ResourceBinding> {
    let StageParameters::Variant(parameters) = parameters else {
        return None;
    };
    let declared = parameters.bindings.iter_mut().find(|binding| {
        binding.name == INSTANCE_DATA
            && matches!(
                binding.kind,
                ResourceKind::Buffer | ResourceKind::ConstantBuffer
            )
    })?;
    declared.kind = ResourceKind::Buffer;
    let prepared = module.bindings.iter().find(|binding| {
        binding.set == u32::from(declared.slot.set)
            && binding.unity_binding == u32::from(declared.slot.binding)
    })?;
    Some(naga::ResourceBinding {
        group: prepared.set,
        binding: prepared.binding,
    })
}

pub(super) fn lower(
    words: &[u32],
    at: naga::ResourceBinding,
) -> Result<(Cow<'_, [u32]>, Option<u64>), ModuleError> {
    let mut module = rspirv::dr::load_words(words).map_err(|e| invalid(e.to_string()))?;
    let Some(window) = window(&module, at)? else {
        return Ok((Cow::Borrowed(words), None));
    };
    loads::guard(&mut module, &window)?;
    Ok((Cow::Owned(module.assemble()), Some(window.bytes)))
}

struct Window {
    variable: u32,
    /// Single-member wrapping structs to pass before indexing the raw array.
    depth: usize,
    count: u32,
    bytes: u64,
}

type Definitions<'a> = HashMap<u32, &'a Instruction>;

fn variable_at(module: &Module, at: naga::ResourceBinding) -> Option<&Instruction> {
    let mut groups = HashMap::new();
    let mut bindings = HashMap::new();
    for inst in &module.annotations {
        match (inst.class.opcode, inst.operands.as_slice()) {
            (
                Op::Decorate,
                [
                    Operand::IdRef(id),
                    Operand::Decoration(Decoration::DescriptorSet),
                    Operand::LiteralBit32(group),
                ],
            ) => {
                groups.insert(*id, *group);
            }
            (
                Op::Decorate,
                [
                    Operand::IdRef(id),
                    Operand::Decoration(Decoration::Binding),
                    Operand::LiteralBit32(binding),
                ],
            ) => {
                bindings.insert(*id, *binding);
            }
            _ => {}
        }
    }
    module.types_global_values.iter().find(|inst| {
        inst.class.opcode == Op::Variable
            && inst.result_id.is_some_and(|id| {
                groups.get(&id) == Some(&at.group) && bindings.get(&id) == Some(&at.binding)
            })
    })
}

fn window(module: &Module, at: naga::ResourceBinding) -> Result<Option<Window>, ModuleError> {
    let Some(variable) = variable_at(module, at) else {
        return Ok(None);
    };
    let defs: Definitions<'_> = module
        .types_global_values
        .iter()
        .filter_map(|inst| inst.result_id.map(|id| (id, inst)))
        .collect();
    let pointee = variable
        .result_type
        .and_then(|ty| defs.get(&ty))
        .and_then(|pointer| pointer.operands.get(1))
        .and_then(id)
        .ok_or_else(|| invalid("missing instance-data pointee"))?;
    let (array, depth) = array_at_zero(module, &defs, pointee)?;
    if array.class.opcode == Op::TypeRuntimeArray {
        return Ok(None);
    }
    let count = array
        .operands
        .get(1)
        .and_then(id)
        .and_then(|id| literal(&defs, id))
        .filter(|&count| count != 0)
        .ok_or_else(|| invalid("instance-data array length is not a nonzero literal"))?;
    let array_id = array
        .result_id
        .ok_or_else(|| invalid("missing instance-data array id"))?;
    let stride = array_stride(module, array_id)
        .ok_or_else(|| invalid("missing instance-data array stride"))?;
    let variable_id = variable
        .result_id
        .ok_or_else(|| invalid("missing instance-data variable id"))?;
    Ok(Some(Window {
        variable: variable_id,
        depth,
        count,
        bytes: u64::from(count) * u64::from(stride),
    }))
}

fn array_at_zero<'a>(
    module: &Module,
    defs: &Definitions<'a>,
    mut ty: u32,
) -> Result<(&'a Instruction, usize), ModuleError> {
    let mut depth = 0;
    while let Some(&inst) = defs.get(&ty) {
        match (inst.class.opcode, inst.operands.as_slice()) {
            (Op::TypeArray | Op::TypeRuntimeArray, _) => return Ok((inst, depth)),
            (Op::TypeStruct, [Operand::IdRef(member)]) if member_at_zero(module, ty) => {
                ty = *member;
                depth += 1;
                if depth > defs.len() {
                    break;
                }
            }
            _ => break,
        }
    }
    Err(invalid(
        "expected a single instance-data array at byte zero",
    ))
}

fn member_at_zero(module: &Module, ty: u32) -> bool {
    module.annotations.iter().any(|inst| {
        inst.class.opcode == Op::MemberDecorate
            && inst.operands
                == [
                    Operand::IdRef(ty),
                    Operand::LiteralBit32(0),
                    Operand::Decoration(Decoration::Offset),
                    Operand::LiteralBit32(0),
                ]
    })
}

fn array_stride(module: &Module, array: u32) -> Option<u32> {
    module
        .annotations
        .iter()
        .find_map(|inst| match (inst.class.opcode, inst.operands.as_slice()) {
            (
                Op::Decorate,
                [
                    Operand::IdRef(ty),
                    Operand::Decoration(Decoration::ArrayStride),
                    Operand::LiteralBit32(stride),
                ],
            ) if *ty == array && *stride != 0 => Some(*stride),
            _ => None,
        })
}

fn literal(defs: &Definitions<'_>, value: u32) -> Option<u32> {
    let inst = defs.get(&value)?;
    match (inst.class.opcode, inst.operands.as_slice()) {
        (Op::Constant, [Operand::LiteralBit32(word)]) => Some(*word),
        (Op::ConstantNull, []) => Some(0),
        _ => None,
    }
}

fn invalid(what: impl std::fmt::Display) -> ModuleError {
    ModuleError::Parse(format!("{INSTANCE_DATA}: {what}"))
}
