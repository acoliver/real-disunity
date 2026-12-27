use super::{GameResourceError, GameResources, GameTexture, GameTextureRegion};
use worldrunner_render_post::PrepareContext;

impl GameResources {
    /// Stages `bytes` into the region of `texture` in this frame, in staging order with other
    /// frame work. A cancelled or failed frame copies nothing.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle, or
    /// [`GameResourceError::TextureWrite`] for an invalid mip or region, a byte count mismatch,
    /// or a depth or block-compressed texture.
    pub fn write_texture(
        &self,
        context: &mut PrepareContext<'_>,
        texture: GameTexture,
        region: GameTextureRegion,
        bytes: &[u8],
    ) -> Result<(), GameResourceError> {
        let store = self.store.read();
        let declared = self.texture(&store, texture)?;
        let texture_resource = declared.texture.resource();
        let refuse = |reason| GameResourceError::TextureWrite {
            label: declared.label.clone(),
            reason,
        };
        let extent = write_extent(&texture_resource, region, &refuse)?;
        let texel_bytes = u64::from(texture_resource.format().block_copy_size(None).unwrap_or(0));
        let expected = region
            .size
            .iter()
            .try_fold(texel_bytes, |bytes, extent| {
                bytes.checked_mul(u64::from(*extent))
            })
            .ok_or_else(|| refuse("the region byte count overflows".to_owned()))?;
        if bytes.len() as u64 != expected {
            return Err(refuse(format!(
                "the region needs {expected} bytes, got {}",
                bytes.len()
            )));
        }
        context.upload_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture_resource,
                mip_level: region.mip,
                origin: wgpu::Origin3d {
                    x: region.origin[0],
                    y: region.origin[1],
                    z: region.origin[2],
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            extent,
        );
        Ok(())
    }
}

fn write_extent(
    texture: &wgpu::Texture,
    region: GameTextureRegion,
    refuse: &impl Fn(String) -> GameResourceError,
) -> Result<wgpu::Extent3d, GameResourceError> {
    if texture.format().is_depth_stencil_format() || texture.format().is_compressed() {
        return Err(refuse(
            "depth and block-compressed formats cannot be written".to_owned(),
        ));
    }
    if region.mip >= texture.mip_level_count() {
        return Err(refuse(format!("mip {} is outside the texture", region.mip)));
    }
    if region.size.contains(&0) {
        return Err(refuse("the region is empty".to_owned()));
    }
    let mip = mip_extent(texture, region.mip);
    let bounds = [mip.width, mip.height, mip.depth_or_array_layers];
    if (0..3).any(|axis| {
        region.origin[axis]
            .checked_add(region.size[axis])
            .is_none_or(|end| end > bounds[axis])
    }) {
        return Err(refuse("the region is outside the texture mip".to_owned()));
    }
    Ok(wgpu::Extent3d {
        width: region.size[0],
        height: region.size[1],
        depth_or_array_layers: region.size[2],
    })
}

fn mip_extent(texture: &wgpu::Texture, mip: u32) -> wgpu::Extent3d {
    let base = texture.size();
    wgpu::Extent3d {
        width: (base.width >> mip).max(1),
        height: (base.height >> mip).max(1),
        depth_or_array_layers: if texture.dimension() == wgpu::TextureDimension::D3 {
            (base.depth_or_array_layers >> mip).max(1)
        } else {
            base.depth_or_array_layers
        },
    }
}
