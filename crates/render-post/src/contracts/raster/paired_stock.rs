use super::RasterPass;
use crate::contracts::CheckedView;

/// Facts borrowed from the descriptor passed to the original render-pass opening.
pub struct OpenedRaster<'a> {
    pub(super) checked: &'a RasterPass,
    pub(super) descriptor: &'a wgpu::RenderPassDescriptor<'a>,
    #[cfg(feature = "test-support")]
    encoder: Option<StockEncoderWitness>,
}

impl<'a> OpenedRaster<'a> {
    pub(super) fn new(
        checked: &'a RasterPass,
        descriptor: &'a wgpu::RenderPassDescriptor<'a>,
        encoder: &wgpu::CommandEncoder,
    ) -> Self {
        #[cfg(not(feature = "test-support"))]
        let _ = encoder;
        Self {
            checked,
            descriptor,
            #[cfg(feature = "test-support")]
            encoder: StockEncoderWitness::for_encoder(encoder).ok(),
        }
    }
}

/// Opaque encoder identity captured alongside the actual stock descriptor.
#[cfg(feature = "test-support")]
pub struct StockEncoderWitness {
    publications: worldrunner_render_gpu::submission::Publications,
    /// The address of the encoder, as an identity only.
    encoder_slot: usize,
}

#[cfg(feature = "test-support")]
impl StockEncoderWitness {
    pub fn for_encoder(
        encoder: &wgpu::CommandEncoder,
    ) -> Result<Self, worldrunner_render_gpu::submission::TransactionError> {
        Ok(Self {
            publications: worldrunner_render_gpu::submission::Publications::for_encoder(encoder)?,
            encoder_slot: std::ptr::from_ref(encoder).addr(),
        })
    }

    pub fn publications(&self) -> &worldrunner_render_gpu::submission::Publications {
        &self.publications
    }

    pub fn same_encoder_slot(&self, other: &Self) -> bool {
        self.encoder_slot == other.encoder_slot
    }
}

/// The actual stock render pass and descriptor, kept indivisible through one feature dispatch.
#[cfg(feature = "test-support")]
pub struct StockDraw<'draw, 'opened, 'pass> {
    pass: &'draw mut wgpu::RenderPass<'pass>,
    opened: &'opened OpenedRaster<'opened>,
    entry: crate::PassEntry,
}

#[cfg(feature = "test-support")]
impl<'draw, 'opened, 'pass> StockDraw<'draw, 'opened, 'pass> {
    pub(super) fn new(
        pass: &'draw mut wgpu::RenderPass<'pass>,
        opened: &'opened OpenedRaster<'opened>,
        entry: crate::PassEntry,
    ) -> Self {
        Self {
            pass,
            opened,
            entry,
        }
    }

    pub(crate) fn reborrow(&mut self) -> StockDraw<'_, '_, 'pass> {
        StockDraw {
            pass: &mut *self.pass,
            opened: self.opened,
            entry: self.entry,
        }
    }

    pub fn draw_unobserved<F: crate::PreparedFeature + ?Sized>(
        self,
        feature: &F,
        context: &crate::DrawContext,
    ) -> crate::DrawRecord {
        feature.draw(context, self.pass)
    }

    pub(crate) fn pass_mut(&mut self) -> &mut wgpu::RenderPass<'pass> {
        self.pass
    }

    pub(crate) fn opened(&self) -> &'opened OpenedRaster<'opened> {
        self.opened
    }

    pub(crate) const fn entry(&self) -> crate::PassEntry {
        self.entry
    }
}

/// Post-draw facts that cannot be constructed without recording the bound copy on its paired pass.
#[cfg(feature = "test-support")]
pub struct StockCopyDraw<'a> {
    source: &'a crate::CopySource,
    opened: &'a OpenedRaster<'a>,
    entry: crate::PassEntry,
}

#[cfg(feature = "test-support")]
impl<'a> StockCopyDraw<'a> {
    pub(crate) fn new(
        source: &'a crate::CopySource,
        opened: &'a OpenedRaster<'a>,
        entry: crate::PassEntry,
    ) -> Self {
        Self {
            source,
            opened,
            entry,
        }
    }

    pub fn source(&self) -> &crate::CopySource {
        self.source
    }

    pub const fn raster_id(&self) -> super::RasterId {
        self.opened.checked.id
    }

    pub const fn entry(&self) -> crate::PassEntry {
        self.entry
    }

    pub fn descriptor(&self) -> &wgpu::RenderPassDescriptor<'a> {
        self.opened.descriptor
    }

    pub fn checked_color(&self, index: usize) -> Option<&CheckedView> {
        self.opened
            .checked
            .colors
            .get(index)
            .and_then(Option::as_ref)
            .map(|color| &color.view)
    }

    pub fn checked_depth(&self) -> Option<&CheckedView> {
        self.opened.checked.depth.as_ref().map(|depth| &depth.view)
    }

    pub fn encoder_witness(&self) -> Option<&StockEncoderWitness> {
        self.opened.encoder.as_ref()
    }
}
