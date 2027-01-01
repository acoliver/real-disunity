//! The textures a frame's operations leave for the scene that follows them.
//!
//! The frame's registry does not know the names a frame plan reads by, so the host names each
//! texture it exports. An export is checked against what the operations wrote: a cell no
//! operation wrote has nothing for a scene pass to read.

use worldrunner_render_post::ResourceRef;
use worldrunner_render_post::contracts::{AllocationKey, TypedWork, writes_texture_contents};

use crate::ids::TextureId;
use crate::offscreen::Export;

use super::OffscreenOperations;
use super::error::OffscreenError;

impl OffscreenOperations {
    /// Whether the pending work declares a checked write to `resource` on admission.
    #[must_use]
    pub fn exports(&self, resource: ResourceRef) -> bool {
        self.exports
            .iter()
            .any(|export| export.resource == resource)
    }

    /// Whether the operations leave new contents in one mip and layer of `texture`, by the rule
    /// that names the cell's writer on admission: a pass that loads and stores the cell and has
    /// no draw that may write it leaves none. `false` for a texture the frame does not use.
    ///
    /// # Errors
    /// Fails with the contract's error for a transfer that the list could not be admitted with.
    pub fn writes_contents(
        &self,
        texture: TextureId,
        mip: u32,
        layer: u32,
    ) -> Result<bool, OffscreenError> {
        let Some(native) = self.tracker.primary_texture(texture) else {
            return Ok(false);
        };
        Ok(writes_texture_contents(
            self.operations(),
            native,
            mip,
            layer,
        )?)
    }

    /// External readback staging keys for the standalone packet diagnostic. Exports and
    /// terminal capture prevent this list from being used as a complete set.
    #[must_use]
    pub fn diagnostic_external_keys(&self) -> Option<Vec<AllocationKey>> {
        if !self.exports.is_empty() || self.terminal.is_some() || self.terminal_image.is_some() {
            return None;
        }
        Some(
            self.operations()
                .iter()
                .filter_map(|op| match &op.work {
                    TypedWork::ReadbackTexture { destination, .. }
                    | TypedWork::ReadbackBuffer { destination, .. } => {
                        Some(destination.allocation())
                    }
                    _ => None,
                })
                .collect(),
        )
    }

    /// Names one mip and layer of a texture of the frame, which the operations write, as
    /// `resource` for the consumer choosing which screen to present. The frame compiler checks
    /// the physical producer at the consumer entry.
    ///
    /// # Errors
    /// Fails when the texture is not one the frame uses, has no such mip and layer, or the
    /// operations never write it, when `resource` names another mip or layer, and when
    /// `resource` is already exported.
    pub fn export(
        &mut self,
        texture: TextureId,
        mip: u32,
        layer: u32,
        resource: ResourceRef,
    ) -> Result<(), OffscreenError> {
        let imported = self
            .tracker
            .imported(texture)
            .ok_or(OffscreenError::UnknownTexture(texture))?;
        if mip >= imported.mips || layer >= imported.layers {
            return Err(OffscreenError::NoSuchSubresource {
                texture,
                mip,
                element: layer,
            });
        }
        // A pass samples the mip and layer its resource names, so the name must be the cell
        // the export checked; otherwise validation accepts a read of a cell nothing wrote.
        if (resource.mip, resource.layer) != (mip, layer) {
            return Err(OffscreenError::ExportNamesAnotherSubresource {
                resource,
                mip,
                element: layer,
            });
        }
        if !self.writes_contents(texture, mip, layer)? {
            return Err(OffscreenError::NotWritten {
                texture,
                mip,
                element: layer,
            });
        }
        if self.exports(resource) {
            return Err(OffscreenError::ExportedTwice(resource));
        }
        let texture = self
            .tracker
            .primary_texture(texture)
            .ok_or(OffscreenError::UnknownTexture(texture))?
            .clone();
        self.exports.push(Export { resource, texture });
        Ok(())
    }
}
