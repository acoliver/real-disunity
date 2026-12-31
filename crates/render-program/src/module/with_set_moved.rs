use super::{ModuleError, StageModule, StageSource};
use crate::spirv::{HEADER_WORDS, opcode};
use rspirv::spirv::{Decoration, MAGIC_NUMBER, Op};

impl StageModule {
    /// A copy of this SPIR-V stage with every resource of descriptor set `from` in set `to`.
    /// Binding numbers, names and every other word stay the same.
    ///
    /// # Errors
    /// Fails with `Parse` for WGSL, for a missing header or a truncated instruction, and when
    /// `to` already holds a resource, because two resources could then share an address.
    pub fn with_set_moved(&self, from: u32, to: u32) -> Result<Self, ModuleError> {
        let StageSource::SpirV(words) = &self.source else {
            return Err(ModuleError::Parse(
                "descriptor sets can only be moved in SPIR-V modules".into(),
            ));
        };
        if words.len() < HEADER_WORDS || words[0] != MAGIC_NUMBER {
            return Err(ModuleError::Parse(
                "missing or invalid SPIR-V header".into(),
            ));
        }

        let mut rewritten = words.to_vec();
        let mut cursor = HEADER_WORDS;
        let mut destination_occupied = false;
        while cursor < words.len() {
            let count = (words[cursor] >> 16) as usize;
            let Some(end) = cursor
                .checked_add(count)
                .filter(|end| count > 0 && *end <= words.len())
            else {
                return Err(ModuleError::Parse(format!(
                    "truncated SPIR-V instruction at word {cursor}"
                )));
            };
            let instruction = &words[cursor..end];
            if opcode(instruction) == Op::Decorate as u32
                && instruction.len() == 4
                && instruction[2] == Decoration::DescriptorSet as u32
            {
                if instruction[3] == to {
                    destination_occupied = true;
                }
                if instruction[3] == from {
                    rewritten[cursor + 3] = to;
                }
            }
            cursor = end;
        }
        if from != to && destination_occupied {
            return Err(ModuleError::Parse(format!(
                "descriptor set {to} is already occupied"
            )));
        }

        Ok(Self {
            source: StageSource::SpirV(rewritten.into()),
            entry_point: self.entry_point.clone(),
            kind: self.kind,
        })
    }
}
