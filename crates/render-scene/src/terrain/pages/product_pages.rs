use super::selection::PageKey;
use std::collections::HashMap;
use thiserror::Error;
use worldrunner_render_gpu::{census::Tracked, submission::SubmissionAuthority};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageProductDescriptor {
    pub label: &'static str,
    pub format: wgpu::TextureFormat,
    pub mip_count: u32,
    pub usage: wgpu::TextureUsages,
}

impl PageProductDescriptor {
    pub const fn new(
        label: &'static str,
        format: wgpu::TextureFormat,
        mip_count: u32,
        usage: wgpu::TextureUsages,
    ) -> Self {
        Self {
            label,
            format,
            mip_count,
            usage,
        }
    }

    pub const fn format(self) -> wgpu::TextureFormat {
        self.format
    }

    pub const fn mip_count(self) -> u32 {
        self.mip_count
    }
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ProductPagesError {
    #[error("page extent dimensions and slot count must be positive")]
    EmptyExtentOrSlots,
    #[error("product extent is not aligned to its format block size")]
    ExtentNotBlockAligned { product: usize },
    #[error("product mip count is outside the extent's mip chain")]
    InvalidMipCount { product: usize },
    #[error("product slot count exceeds the device texture-array layer limit")]
    TooManySlots { requested: u32, available: u32 },
    #[error("BC-compressed products require TEXTURE_COMPRESSION_BC")]
    MissingBcCompression,
}

pub struct ProductPages {
    extent: [u32; 2],
    descriptors: Vec<PageProductDescriptor>,
    textures: Vec<Tracked<wgpu::Texture>>,
    slots: Vec<Option<PageKey>>,
    resident: HashMap<PageKey, u32>,
}

impl ProductPages {
    pub fn new(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        page_extent: [u32; 2],
        slots: u32,
        products: Vec<PageProductDescriptor>,
    ) -> Result<Self, ProductPagesError> {
        Self::validate(device, page_extent, slots, &products)?;
        let textures = products
            .iter()
            .map(|product| {
                authority.census().create_texture(
                    device,
                    worldrunner_render_gpu::census::ResourceClass::TerrainPage,
                    &wgpu::TextureDescriptor {
                        label: Some(product.label),
                        size: wgpu::Extent3d {
                            width: page_extent[0],
                            height: page_extent[1],
                            depth_or_array_layers: slots,
                        },
                        mip_level_count: product.mip_count,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: product.format,
                        usage: product.usage,
                        view_formats: &[],
                    },
                )
            })
            .collect();
        Ok(Self {
            extent: page_extent,
            descriptors: products,
            textures,
            slots: vec![None; usize::try_from(slots).expect("u32 fits usize")],
            resident: HashMap::new(),
        })
    }

    fn validate(
        device: &wgpu::Device,
        extent: [u32; 2],
        slots: u32,
        products: &[PageProductDescriptor],
    ) -> Result<(), ProductPagesError> {
        if extent.contains(&0) || slots == 0 {
            return Err(ProductPagesError::EmptyExtentOrSlots);
        }
        if slots > device.limits().max_texture_array_layers {
            return Err(ProductPagesError::TooManySlots {
                requested: slots,
                available: device.limits().max_texture_array_layers,
            });
        }
        let maximum_mips = u32::BITS - extent[0].max(extent[1]).leading_zeros();
        for (index, product) in products.iter().enumerate() {
            let (block_width, block_height) = product.format.block_dimensions();
            if !extent[0].is_multiple_of(block_width) || !extent[1].is_multiple_of(block_height) {
                return Err(ProductPagesError::ExtentNotBlockAligned { product: index });
            }
            if product.mip_count == 0 || product.mip_count > maximum_mips {
                return Err(ProductPagesError::InvalidMipCount { product: index });
            }
            if is_bc_format(product.format)
                && !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            {
                return Err(ProductPagesError::MissingBcCompression);
            }
        }
        Ok(())
    }

    pub fn product_descriptors(&self) -> &[PageProductDescriptor] {
        &self.descriptors
    }

    pub fn product_views(&self) -> Vec<wgpu::TextureView> {
        self.textures
            .iter()
            .map(|texture| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..Default::default()
                })
            })
            .collect()
    }

    pub fn product_texture(&self, product: usize) -> &wgpu::Texture {
        &self.textures[product]
    }

    pub fn slot_view(&self, product: usize, slot: u32, mip: u32) -> wgpu::TextureView {
        assert!(slot < u32::try_from(self.slots.len()).expect("slot count originated as u32"));
        let descriptor = self.descriptors[product];
        assert!(mip < descriptor.mip_count);
        self.textures[product].create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_mip_level: mip,
            mip_level_count: Some(1),
            base_array_layer: slot,
            array_layer_count: Some(1),
            ..Default::default()
        })
    }

    pub fn reserve(&mut self, key: PageKey) -> Option<u32> {
        if let Some(&slot) = self.resident.get(&key) {
            return Some(slot);
        }
        let slot = self.slots.iter().position(Option::is_none)?;
        self.slots[slot] = Some(key);
        let slot = u32::try_from(slot).expect("slot count originated as u32");
        self.resident.insert(key, slot);
        Some(slot)
    }

    pub fn release(&mut self, key: PageKey) {
        if let Some(slot) = self.resident.remove(&key) {
            self.slots[usize::try_from(slot).expect("slot count originated as u32")] = None;
        }
    }

    pub fn slot(&self, key: PageKey) -> Option<u32> {
        self.resident.get(&key).copied()
    }

    pub fn resident(&self) -> impl Iterator<Item = (PageKey, u32)> + '_ {
        self.resident.iter().map(|(&key, &slot)| (key, slot))
    }

    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
}

fn is_bc_format(format: wgpu::TextureFormat) -> bool {
    matches!(
        format,
        wgpu::TextureFormat::Bc1RgbaUnorm
            | wgpu::TextureFormat::Bc1RgbaUnormSrgb
            | wgpu::TextureFormat::Bc2RgbaUnorm
            | wgpu::TextureFormat::Bc2RgbaUnormSrgb
            | wgpu::TextureFormat::Bc3RgbaUnorm
            | wgpu::TextureFormat::Bc3RgbaUnormSrgb
            | wgpu::TextureFormat::Bc4RUnorm
            | wgpu::TextureFormat::Bc4RSnorm
            | wgpu::TextureFormat::Bc5RgUnorm
            | wgpu::TextureFormat::Bc5RgSnorm
            | wgpu::TextureFormat::Bc6hRgbUfloat
            | wgpu::TextureFormat::Bc6hRgbFloat
            | wgpu::TextureFormat::Bc7RgbaUnorm
            | wgpu::TextureFormat::Bc7RgbaUnormSrgb
    )
}
