//! Checked full-cell copy from one retained frame view into one planned prepared view.
use super::{
    AttachmentView, FrameError, PrepareContext, PreparedAccess, PreparedCommands, PreparedRefusal,
    PreparedWrite, ResourceRef,
};

struct RetainedCellCopy {
    source: wgpu::Texture,
    source_mip: u32,
    source_layer: u32,
    destination: wgpu::Texture,
    destination_mip: u32,
    destination_layer: u32,
    extent: wgpu::Extent3d,
}

impl PreparedCommands for RetainedCellCopy {
    fn writes(&self) -> Vec<PreparedWrite> {
        vec![PreparedWrite::layer(
            &self.destination,
            self.destination_mip,
            self.destination_layer,
        )]
    }

    fn retain(&self, _: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        Ok(())
    }

    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
    ) -> Result<(), PreparedRefusal> {
        encoder.push_debug_group(label);
        encoder.copy_texture_to_texture(
            cell_info(&self.source, self.source_mip, self.source_layer),
            cell_info(
                &self.destination,
                self.destination_mip,
                self.destination_layer,
            ),
            self.extent,
        );
        encoder.pop_debug_group();
        Ok(())
    }
}

fn cell_info(
    texture: &wgpu::Texture,
    mip_level: u32,
    layer: u32,
) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level,
        origin: wgpu::Origin3d {
            x: 0,
            y: 0,
            z: layer,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

fn validate_cell_pair(
    source: &AttachmentView,
    destination: &AttachmentView,
) -> Result<wgpu::Extent3d, FrameError> {
    let src_ref = source.resource();
    let dst_ref = destination.resource();
    let src_tex = source.texture();
    let dst_tex = destination.texture();
    if src_tex == dst_tex && src_ref.mip == dst_ref.mip && src_ref.layer == dst_ref.layer {
        return Err(FrameError::AttachmentHazard(dst_ref));
    }
    if src_tex.sample_count() != 1 || !src_tex.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        return Err(FrameError::AttachmentView(src_ref));
    }
    if dst_tex.sample_count() != 1
        || !dst_tex.usage().contains(wgpu::TextureUsages::COPY_DST)
        || source.format() != destination.format()
        || source.size() != destination.size()
    {
        return Err(FrameError::AttachmentView(dst_ref));
    }
    let [width, height] = crate::contracts::physical_extent(dst_tex, dst_ref.mip);
    Ok(wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    })
}

impl PrepareContext<'_> {
    /// Stages a checked full-cell copy from retained `source` into prepared `destination`,
    /// recording the read and full destination write through [`Self::record_prepared`].
    ///
    /// Both views must select distinct single-sampled cells with identical format and logical mip
    /// dimensions before compressed-block rounding, with `COPY_SRC` on `source` and `COPY_DST` on
    /// `destination`.
    ///
    /// # Errors
    /// [`FrameError::PreparedOutsidePreparation`], [`FrameError::AttachmentView`],
    /// [`FrameError::UnplannedWrite`], [`FrameError::RepeatedPreparedWrite`],
    /// [`FrameError::MissingProducer`], [`FrameError::AttachmentHazard`], or
    /// [`FrameError::PreparedRefused`] as for [`Self::record_prepared`]. Nothing is staged on
    /// refusal.
    pub fn copy_retained_cell(
        &mut self,
        source: ResourceRef,
        destination: ResourceRef,
    ) -> Result<(), FrameError> {
        if !self.preparing {
            return Err(FrameError::PreparedOutsidePreparation);
        }
        let extent = {
            let src_view = self.resource(source)?;
            let dst_view = self.resource(destination)?;
            validate_cell_pair(src_view, dst_view)?
        };
        let src_tex = self.resource(source)?.texture().clone();
        let dst_tex = self.resource(destination)?.texture().clone();
        self.record_prepared(
            "retained cell copy",
            PreparedAccess {
                reads: &[source],
                writes: &[destination],
            },
            Box::new(RetainedCellCopy {
                source: src_tex,
                source_mip: source.mip,
                source_layer: source.layer,
                destination: dst_tex,
                destination_mip: destination.mip,
                destination_layer: destination.layer,
                extent,
            }),
        )
    }
}
