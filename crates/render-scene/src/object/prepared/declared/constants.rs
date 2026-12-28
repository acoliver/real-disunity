//! Frame constants: the checks of a selected frame's pairs and the upload of changed blocks.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parking_lot::RwLock;
use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_post::PrepareContext;

use super::error::ConstantsFault;
use super::{BlockBytes, FrameConstants, GameProgramError, PreparedObjects};
use crate::draw::DeclaredChoiceConstants;
use crate::object::{GameMaterialProgram, InstanceGroup};

/// The checked constants of the latest selection, until the commit of its frame takes them.
pub(super) struct SelectedConstants {
    transaction: u64,
    choices: Vec<DeclaredChoiceConstants>,
}

/// Checks `bytes` against the block `program` declares at index `block`.
pub(super) fn check_block(
    program: &GameMaterialProgram,
    block: u32,
    bytes: &[u8],
) -> Result<(), ConstantsFault> {
    let declared = program
        .frame_constants
        .iter()
        .find(|declared| declared.index == block)
        .ok_or(ConstantsFault::Undeclared)?;
    if bytes.len() != declared.bytes as usize {
        return Err(ConstantsFault::Size {
            declared: declared.bytes,
            got: bytes.len(),
        });
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(ConstantsFault::Unaligned { got: bytes.len() });
    }
    Ok(())
}

impl FrameConstants {
    /// The constants of a new buffer, which the device fills with zeros.
    pub(super) fn new(buffer: Tracked<wgpu::Buffer>, blocks: BTreeMap<u32, (u64, u64)>) -> Self {
        let zeros: BlockBytes = blocks
            .iter()
            .map(|(&block, &(_, size))| {
                let size = usize::try_from(size).expect("a constant block fits the address space");
                (block, vec![0; size].into())
            })
            .collect();
        Self {
            buffer,
            blocks,
            submitted: Arc::new(RwLock::new(zeros.clone())),
            sent: Arc::new(RwLock::new(zeros)),
        }
    }

    /// Uploads the `wanted` blocks that differ from the last submitted ones. A cancelled frame
    /// leaves them owed.
    fn stage<'a>(
        &self,
        context: &mut PrepareContext<'_>,
        wanted: impl Iterator<Item = (u32, &'a Arc<[u8]>)>,
    ) {
        let changed: BlockBytes = {
            let submitted = self.submitted.read();
            wanted
                .filter(|(block, bytes)| {
                    submitted
                        .get(block)
                        .is_none_or(|held| !Arc::ptr_eq(held, bytes) && held != *bytes)
                })
                .map(|(block, bytes)| (block, bytes.clone()))
                .collect()
        };
        if changed.is_empty() {
            return;
        }
        for (block, bytes) in &changed {
            let (offset, _) = self.blocks[block];
            context.upload_buffer(&self.buffer, offset, bytes);
        }
        let submitted = self.submitted.clone();
        crate::compositor::publication::stage(context, &self.submitted, move || {
            submitted.write().extend(changed);
        });
    }
}

impl PreparedObjects {
    /// Checks the constants of a selected frame against the installed programs. Every block that
    /// the choice of a group declares must be given. Nothing changes here.
    pub(crate) fn check_constants(
        &self,
        groups: &[InstanceGroup],
        constants: &[DeclaredChoiceConstants],
    ) -> Result<(), GameProgramError> {
        let mut given = BTreeMap::new();
        for pair in constants {
            let (format, choice) = (pair.format, pair.choice);
            if given.insert((format, choice), pair).is_some() {
                return Err(GameProgramError::ConstantsTwice { format, choice });
            }
            let material = self
                .declared
                .materials
                .get(&(format, choice))
                .ok_or(GameProgramError::ConstantsWithoutChoice { format, choice })?;
            for (block, bytes) in pair.blocks() {
                if !bytes.is_empty() {
                    check_block(&material.program, block, bytes)
                        .map_err(|fault| constants_error((format, choice), block, fault))?;
                }
            }
        }
        self.require_constants(groups, &given)
    }

    fn require_constants(
        &self,
        groups: &[InstanceGroup],
        given: &BTreeMap<(u16, u16), &DeclaredChoiceConstants>,
    ) -> Result<(), GameProgramError> {
        let choices: BTreeSet<_> = groups
            .iter()
            .map(|group| (group.format, group.choice))
            .collect();
        for key in choices {
            // The group checks refuse a group whose choice has no program.
            let Some(material) = self.declared.materials.get(&key) else {
                continue;
            };
            for declared in &material.program.frame_constants {
                let filled = given.get(&key).is_some_and(|pair| {
                    pair.blocks()
                        .iter()
                        .any(|(block, bytes)| *block == declared.index && !bytes.is_empty())
                });
                if !filled {
                    return Err(constants_error(
                        key,
                        declared.index,
                        ConstantsFault::Missing,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Keeps `constants`, which `check_constants` accepted, for the commit of `transaction`.
    pub(crate) fn select_constants(&self, transaction: u64, constants: &[DeclaredChoiceConstants]) {
        *self.declared.selected_constants.write() = Some(SelectedConstants {
            transaction,
            choices: constants.to_vec(),
        });
    }

    /// Stages what the declared groups of this frame still need in their buffers. `sourced` says
    /// whether the route has a frame source.
    pub(crate) fn stage_declared_inputs(&self, context: &mut PrepareContext<'_>, sourced: bool) {
        self.stage_group_records(context);
        self.stage_group_blocks(context);
        if sourced {
            self.stage_selected_constants(context);
        } else {
            self.stage_sent_constants(context);
        }
    }

    /// Stages the constants selected in this transaction. The depth prefix of a route with its
    /// own depth commits before the selection of its frame, so it stages none.
    fn stage_selected_constants(&self, context: &mut PrepareContext<'_>) {
        let selected = self.declared.selected_constants.write().take();
        let Some(selected) = selected.filter(|held| held.transaction == context.frame_id()) else {
            return;
        };
        for pair in &selected.choices {
            let material = &self.declared.materials[&(pair.format, pair.choice)];
            if let Some(constants) = &material.frame_constants {
                let given = pair.blocks().into_iter();
                constants.stage(context, given.filter(|(_, bytes)| !bytes.is_empty()));
            }
        }
    }

    /// Brings back the constants of the registered groups after a frame source replaced them.
    fn stage_sent_constants(&self, context: &mut PrepareContext<'_>) {
        for material in self.declared.materials.values() {
            if let Some(constants) = &material.frame_constants {
                let sent = constants.sent.read();
                constants.stage(context, sent.iter().map(|(&block, bytes)| (block, bytes)));
            }
        }
    }

    /// The keys of the constant buffers, known before any frame is selected.
    pub(super) fn constant_write_keys(
        &self,
    ) -> impl Iterator<Item = worldrunner_render_gpu::submission::capture::WriteKey> + '_ {
        self.declared
            .materials
            .values()
            .filter_map(|material| material.frame_constants.as_ref())
            .map(|constants| crate::compositor::publication::key(&constants.submitted))
    }
}

fn constants_error(
    (format, choice): (u16, u16),
    block: u32,
    fault: ConstantsFault,
) -> GameProgramError {
    GameProgramError::SelectedConstants {
        format,
        choice,
        block,
        fault,
    }
}
