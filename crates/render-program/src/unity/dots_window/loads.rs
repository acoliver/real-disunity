use std::collections::HashMap;

use rspirv::dr::{Instruction, Module, Operand};
use rspirv::spirv::Op;

use crate::module::ModuleError;
use crate::spirv::{id, instruction};
use crate::spirv_rewrite::Declarations;

use super::{Definitions, Window, invalid, literal};

#[derive(Clone, Copy)]
enum Pointer {
    Block(usize),
    Guarded(u32),
}

struct Guard<'a> {
    module: &'a Module,
    defs: Definitions<'a>,
    types: HashMap<u32, u32>,
    pointers: HashMap<u32, Pointer>,
    decls: Declarations,
    count: u32,
}

pub(super) fn guard(module: &mut Module, window: &Window) -> Result<(), ModuleError> {
    let mut functions = std::mem::take(&mut module.functions);
    let mut guard = Guard {
        module,
        defs: module
            .types_global_values
            .iter()
            .filter_map(|inst| inst.result_id.map(|id| (id, inst)))
            .collect(),
        types: module
            .types_global_values
            .iter()
            .filter_map(typed)
            .collect(),
        pointers: HashMap::from([(window.variable, Pointer::Block(window.depth))]),
        decls: Declarations::new(module)?,
        count: window.count,
    };
    for function in &mut functions {
        guard
            .types
            .extend(function.parameters.iter().filter_map(typed));
        guard.types.extend(
            function
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .filter_map(typed),
        );
        for block in &mut function.blocks {
            let old = std::mem::take(&mut block.instructions);
            for inst in old {
                guard.rewrite(inst, &mut block.instructions)?;
            }
        }
    }
    let bound = guard.decls.bound();
    let declarations = guard.decls.take();
    let header = module
        .header
        .as_mut()
        .ok_or_else(|| invalid("missing SPIR-V module header"))?;
    header.bound = bound;
    module.types_global_values.extend(declarations);
    module.functions = functions;
    Ok(())
}

fn typed(inst: &Instruction) -> Option<(u32, u32)> {
    Some((inst.result_id?, inst.result_type?))
}

impl Guard<'_> {
    fn rewrite(
        &mut self,
        inst: Instruction,
        out: &mut Vec<Instruction>,
    ) -> Result<(), ModuleError> {
        let source = inst
            .operands
            .first()
            .and_then(id)
            .and_then(|id| self.pointers.get(&id).copied());
        match (inst.class.opcode, source) {
            (Op::AccessChain | Op::InBoundsAccessChain, Some(pointer)) => {
                self.access(inst, pointer, out)
            }
            (Op::Load, Some(Pointer::Guarded(condition))) => self.load(inst, condition, out),
            _ => {
                // Refuse pointer escapes, since a load through an untracked alias could bypass the guard.
                if inst
                    .operands
                    .iter()
                    .filter_map(id)
                    .any(|id| self.pointers.contains_key(&id))
                {
                    return Err(invalid(format!(
                        "unsupported pointer use {:?}",
                        inst.class.opcode
                    )));
                }
                out.push(inst);
                Ok(())
            }
        }
    }

    fn access(
        &mut self,
        mut inst: Instruction,
        pointer: Pointer,
        out: &mut Vec<Instruction>,
    ) -> Result<(), ModuleError> {
        let result = inst
            .result_id
            .ok_or_else(|| invalid("access without a result"))?;
        let next = match pointer {
            Pointer::Block(depth) => self.index(&mut inst, depth, out)?,
            Pointer::Guarded(condition) => Some(Pointer::Guarded(condition)),
        };
        if let Some(pointer) = next {
            self.pointers.insert(result, pointer);
        }
        out.push(inst);
        Ok(())
    }

    fn index(
        &mut self,
        inst: &mut Instruction,
        depth: usize,
        out: &mut Vec<Instruction>,
    ) -> Result<Option<Pointer>, ModuleError> {
        let indices = &mut inst.operands[1..];
        if indices
            .iter()
            .take(depth)
            .any(|operand| id(operand).and_then(|id| literal(&self.defs, id)) != Some(0))
        {
            return Err(invalid("nonzero index into the instance-data block"));
        }
        let remaining = depth.saturating_sub(indices.len());
        let Some(index) = indices.get_mut(depth) else {
            return Ok(Some(Pointer::Block(remaining)));
        };
        let address = id(index).ok_or_else(|| invalid("instance-data index is not an ID"))?;
        if literal(&self.defs, address).is_some_and(|index| index < self.count) {
            return Ok(None);
        }
        let ty = *self
            .types
            .get(&address)
            .ok_or_else(|| invalid("missing instance-data index type"))?;
        let int32 = self.defs.get(&ty).is_some_and(|inst| {
            inst.class.opcode == Op::TypeInt
                && inst.operands.first() == Some(&Operand::LiteralBit32(32))
        });
        if !int32 {
            return Err(invalid("instance-data index must be a 32-bit integer"));
        }
        let bool_ty = self.decls.type_id(self.module, Op::TypeBool, vec![])?;
        let count = self.constant(Op::Constant, ty, vec![Operand::LiteralBit32(self.count)])?;
        let zero = self.constant(Op::ConstantNull, ty, vec![])?;
        let condition = self.emit(out, Op::ULessThan, bool_ty, [address, count])?;
        // Select a valid address before the load. Selecting only the result would still issue an OOB read.
        *index = Operand::IdRef(self.emit(out, Op::Select, ty, [condition, address, zero])?);
        Ok(Some(Pointer::Guarded(condition)))
    }

    fn load(
        &mut self,
        mut inst: Instruction,
        mut condition: u32,
        out: &mut Vec<Instruction>,
    ) -> Result<(), ModuleError> {
        let (result, ty) = typed(&inst).ok_or_else(|| invalid("untyped instance-data load"))?;
        let shape = self
            .defs
            .get(&ty)
            .ok_or_else(|| invalid("missing instance-data load type"))?;
        match (shape.class.opcode, shape.operands.as_slice()) {
            (Op::TypeInt | Op::TypeFloat, _) => {}
            (Op::TypeVector, [_, Operand::LiteralBit32(lanes @ 2..=4)]) => {
                let bool_ty = self.decls.type_id(self.module, Op::TypeBool, vec![])?;
                let vector = self.decls.type_id(
                    self.module,
                    Op::TypeVector,
                    vec![Operand::IdRef(bool_ty), Operand::LiteralBit32(*lanes)],
                )?;
                condition = self.emit(
                    out,
                    Op::CompositeConstruct,
                    vector,
                    std::iter::repeat_n(condition, *lanes as usize),
                )?;
            }
            _ => return Err(invalid("expected a scalar or vector instance-data load")),
        }
        let read = self.decls.allocate()?;
        let zero = self.constant(Op::ConstantNull, ty, vec![])?;
        inst.result_id = Some(read);
        out.push(inst);
        out.push(instruction(
            Op::Select,
            Some(ty),
            Some(result),
            [condition, read, zero].map(Operand::IdRef).to_vec(),
        ));
        Ok(())
    }

    fn constant(&mut self, op: Op, ty: u32, operands: Vec<Operand>) -> Result<u32, ModuleError> {
        self.decls.declare(op, Some(ty), operands)
    }

    fn emit(
        &mut self,
        out: &mut Vec<Instruction>,
        op: Op,
        ty: u32,
        args: impl IntoIterator<Item = u32>,
    ) -> Result<u32, ModuleError> {
        let id = self.decls.allocate()?;
        out.push(instruction(
            op,
            Some(ty),
            Some(id),
            args.into_iter().map(Operand::IdRef).collect(),
        ));
        Ok(id)
    }
}
