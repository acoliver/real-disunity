//! Match the depth completion points of the frozen plan to physical program reads.
use super::{AllocationKey, FrameError, PassDeclaration, PassEntry, ResourceRef, TextureRange};

use crate::contracts::{AccessMode, UseKind};

struct DepthWriter {
    key: AllocationKey,
    resource: ResourceRef,
    index: usize,
}

pub(super) struct NativeDepth(Vec<DepthWriter>);

impl NativeDepth {
    pub(super) fn resolve(
        passes: &[PassDeclaration],
        allocation: impl Fn(ResourceRef) -> Result<AllocationKey, FrameError>,
    ) -> Result<Self, FrameError> {
        let mut writers = Vec::new();
        for (resource, index) in crate::frame::opaque_depth_writers(passes) {
            writers.push(DepthWriter {
                key: allocation(resource)?,
                resource,
                index,
            });
        }
        Ok(Self(writers))
    }

    pub(super) fn check_access(
        &self,
        preceding: usize,
        pass: PassEntry,
        key: AllocationKey,
        range: &TextureRange,
        kind: UseKind,
        access: AccessMode,
    ) -> Result<(), FrameError> {
        // Loading a writable attachment continues the depth pass. Its producer version
        // was checked by the timeline, just as for a declared depth writer.
        if kind == UseKind::Attachment && access == AccessMode::ReadWrite {
            return Ok(());
        }
        self.check(preceding, pass, key, range)
    }

    /// `preceding` counts features already compiled. Interleaved programs never advance it.
    fn check(
        &self,
        preceding: usize,
        pass: PassEntry,
        key: AllocationKey,
        range: &TextureRange,
    ) -> Result<(), FrameError> {
        for writer in &self.0 {
            let resource = writer.resource;
            if preceding <= writer.index
                && writer.key == key
                && range.overlaps(&TextureRange::single(
                    resource.mip,
                    resource.layer,
                    wgpu::TextureAspect::DepthOnly,
                ))
            {
                return Err(FrameError::IncompleteDepth { pass, resource });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "native_depth_tests.rs"]
mod tests;
