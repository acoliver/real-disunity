//! What a list of operations leaves in a texture cell. The writer of a cell in a compiled list
//! and a producer's question before admission follow the one rule here.

use super::operation_validation::{Accesses, implicit_accesses};
use super::validation::TextureAccess;
use super::{
    AccessMode, CheckedView, CompiledOperations, ContractError, RasterId, RasterPass,
    TypedOperation, TypedWork, UseKind,
};

#[derive(Clone, Copy)]
struct Cell<'a> {
    texture: &'a wgpu::Texture,
    mip: u32,
    layer: u32,
}

impl Cell<'_> {
    fn is_in(self, view: &CheckedView) -> bool {
        let range = view.range();
        view.view().texture() == self.texture
            && range.mips.contains(&self.mip)
            && range.layers.contains(&self.layer)
    }

    /// The access by which `operation` changes the contents of the cell, a discard included.
    fn changed_by<'a>(
        self,
        operation: &'a TypedOperation,
        accesses: &'a Accesses,
    ) -> Option<TextureAccess<'a>> {
        let mut last = None;
        let mut kept = true;
        for usage in accesses.textures(operation) {
            if usage.access != AccessMode::Read && self.is_in(usage.view) {
                kept &= self.is_kept(&operation.work, &usage);
                last = Some(usage);
            }
        }
        last.filter(|_| !kept)
    }

    /// Whether a write access only carries the cell through: a `Draws` pass that loads and
    /// stores it as an attachment with no draw that may write it.
    fn is_kept(self, work: &TypedWork, usage: &TextureAccess<'_>) -> bool {
        let TypedWork::Draws { pass, draws } = work else {
            return false;
        };
        // A draw with no colour write can still write depth, so only a colour slot is kept
        // past draws.
        usage.kind == UseKind::Attachment
            && usage.access == AccessMode::ReadWrite
            && usage.store
            && (draws.is_empty()
                || self
                    .color_slot(pass)
                    .is_some_and(|slot| !draws.iter().any(|draw| draw.may_write_color(slot))))
    }

    fn color_slot(self, pass: &RasterPass) -> Option<usize> {
        pass.colors
            .iter()
            .position(|color| color.as_ref().is_some_and(|color| self.is_in(&color.view)))
    }
}

impl CompiledOperations {
    /// Returns the index, ID and checked view of the final write to this texture cell.
    /// A final discard leaves no contents, even if an earlier operation stored a value.
    /// A `Draws` pass that loads and stores the cell keeps the earlier writer when it has no
    /// draws, or when the cell is a colour attachment that no draw may write. So a depth-only
    /// clear and a draw with an empty colour mask do not take over the colour they carry.
    #[must_use]
    pub fn last_texture_writer(
        &self,
        texture: &wgpu::Texture,
        mip: u32,
        layer: u32,
    ) -> Option<(usize, RasterId, &CheckedView)> {
        let cell = Cell {
            texture,
            mip,
            layer,
        };
        let (index, id, usage) = self
            .operations
            .iter()
            .zip(self.accesses.iter())
            .enumerate()
            .rev()
            .find_map(|(index, (operation, accesses))| {
                let usage = cell.changed_by(operation, accesses)?;
                Some((index, operation.id, usage))
            })?;
        usage.store.then_some((index, id, usage.view))
    }
}

/// Whether `operations`, not yet compiled, leave new contents in a texture cell: whether
/// [`CompiledOperations::last_texture_writer`] of the compiled list would name a writer.
///
/// # Errors
/// Fails for a transfer or upload that the list could not be compiled with.
pub fn writes_texture_contents(
    operations: &[TypedOperation],
    texture: &wgpu::Texture,
    mip: u32,
    layer: u32,
) -> Result<bool, ContractError> {
    let cell = Cell {
        texture,
        mip,
        layer,
    };
    for operation in operations.iter().rev() {
        let accesses = implicit_accesses(operation)?;
        if let Some(usage) = cell.changed_by(operation, &accesses) {
            return Ok(usage.store);
        }
    }
    Ok(false)
}
