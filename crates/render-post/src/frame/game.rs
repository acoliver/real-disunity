//! The places a game's passes take in the pass list, and what a feature reads of the passes
//! it records into.
use super::{FrameError, PassDeclaration, PassEntry, PrepareContext, ResourceRef};
use crate::contracts::{CheckedView, TextureRange};

/// Where a game's own pass sits among the stock passes of a forward frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GamePlace {
    /// Immediately after the depth/normal prepass and before the deferred G-buffer, depth pyramid,
    /// occlusion metadata and SSAO. These passes load and write the prepass's depth and colour
    /// products, and their depth writes complete the depth with the prepass's, so every reader of
    /// the depth prefix sees what the game drew here. In a frame whose depth prefix is submitted
    /// ahead of the rest, they run in that prefix.
    AfterDepthPrepass,
    /// After the deferred G-buffer and before depth products and screen-space effects. A shared
    /// deferred route and these passes run in the separate depth prefix; a private route remains
    /// in the suffix.
    AfterDeferredGbuffer,
    /// Immediately before the first Opaque entry. Opaque loads what these passes left in the
    /// attachments they share.
    BeforeOpaque,
    /// Immediately after the last Opaque entry, before the contour IDs and the opaque snapshots,
    /// so the snapshots include what these passes drew.
    AfterOpaque,
    /// After the opaque snapshot passes (the contour IDs, the colour snapshot and the depth
    /// snapshots) and before the water, the temporal-mask producers and every other transparent
    /// pass. The frame has the snapshots of the opaque scene by now, so a pass here samples them
    /// and draws over the lit opaque colour that the transparent passes then draw over. It needs
    /// no snapshot of its own to be placed here; it orders after the snapshot writers only when
    /// it declares a read of one.
    AfterOpaqueSnapshots,
    /// After the transparent passes and the post-water depth, before the reflection and
    /// screen-space passes that follow transparency.
    AfterTransparent,
    /// The last place of the frame: after every pass that writes the lit scene colour (Opaque,
    /// the water and transparent passes, the stock reflections and screen-space pass after
    /// transparency, and the game's passes at every other place), and
    /// before the post chain (resolve, bloom, tone mapping) reads that colour. A pass here
    /// draws over the finished scene colour, for example blended particles, and nothing in the
    /// frame draws over it. A frame without HDR post copies the colour to its output as it is,
    /// so the place is still the colour's last writer.
    BeforePost,
}

/// One subresource a pass samples, as the frame's checked compile resolved it: the texture the
/// frame holds for the read, the single mip and layer it covers and the version the pass reads.
/// A read of a layer is one of these for each mip of the layer.
///
/// The compile that made it validated the version against the pass's producer, so a feature that
/// binds exactly these textures and ranges samples what the frame declares the pass reads. A
/// prepared draw kept from an earlier frame is checked against the current frame's reads before
/// it records; nothing of an earlier frame's reads is kept.
#[derive(Clone, Debug)]
pub struct SampledRead {
    resource: ResourceRef,
    view: CheckedView,
}

impl SampledRead {
    pub(crate) const fn new(resource: ResourceRef, view: CheckedView) -> Self {
        Self { resource, view }
    }
    /// The declared subresource: the target's name, its layer and the one mip read.
    pub const fn resource(&self) -> ResourceRef {
        self.resource
    }
    /// The texture the frame holds for the read.
    pub fn texture(&self) -> &wgpu::Texture {
        self.view.view().texture()
    }
    /// The mip, layer and aspect the read covers.
    pub const fn range(&self) -> &TextureRange {
        self.view.range()
    }
    /// The version of the contents the pass reads, which a pass earlier in the frame wrote or
    /// the frame imported.
    pub const fn version(&self) -> u32 {
        self.view.version()
    }
    /// The dimension and format of the checked view of the read.
    pub const fn dimension(&self) -> wgpu::TextureViewDimension {
        self.view.dimension()
    }
    pub const fn format(&self) -> wgpu::TextureFormat {
        self.view.format()
    }
}

impl PrepareContext<'_> {
    /// The frame's validated feature passes in authored order, with the attachments each one is
    /// opened with. Empty outside a frame's own preparation.
    pub fn passes(&self) -> &[PassDeclaration] {
        self.passes
    }
    /// The validated declaration of `entry`, for a feature that must match the pass it records
    /// into.
    ///
    /// # Errors
    /// [`FrameError::MissingPass`] when the frame has no such entry.
    pub fn pass(&self, entry: PassEntry) -> Result<&PassDeclaration, FrameError> {
        self.passes
            .iter()
            .find(|pass| pass.entry() == entry)
            .ok_or(FrameError::MissingPass(entry))
    }
    /// What `entry` samples in this frame, resolved by the frame's checked compile: one
    /// [`SampledRead`] for each subresource its features declare it reads, in declaration order.
    /// Empty for a pass that reads nothing.
    ///
    /// # Errors
    /// [`FrameError::MissingPass`] when the frame has no such entry.
    pub fn sampled_reads(&self, entry: PassEntry) -> Result<&[SampledRead], FrameError> {
        let index = self
            .passes
            .iter()
            .position(|pass| pass.entry() == entry)
            .ok_or(FrameError::MissingPass(entry))?;
        Ok(self.sampled.get(index).map_or(&[], Vec::as_slice))
    }
    /// The frame's encoder, for calls that take one only to name the frame they belong to, such
    /// as retaining a prepared draw's resources until the frame completes. Features record
    /// nothing through it.
    pub fn encoder(&self) -> &wgpu::CommandEncoder {
        self.encoder
    }
}
