use super::selection::PageKey;
use std::collections::{HashMap, HashSet};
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

#[derive(Clone, Debug, Error, PartialEq, Eq)]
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
    #[error("a page-selection stage is already open")]
    StageAlreadyOpen,
    #[error("free product slots cannot hold the staged page selection")]
    InsufficientSlots,
    #[error("every newly selected page must be produced before commit")]
    UnproducedPages,
    #[error("the page is not part of this stage's production set")]
    UnknownStagedPage,
    #[error(transparent)]
    Refused(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}

pub struct ProductPages {
    extent: [u32; 2],
    descriptors: Vec<PageProductDescriptor>,
    textures: Vec<Tracked<wgpu::Texture>>,
    slots: Vec<Option<PageKey>>,
    resident: HashMap<PageKey, u32>,
    published: Vec<(PageKey, u32)>,
    stage_open: bool,
}

pub struct Stage {
    selection: Vec<(PageKey, u32)>,
    production: Vec<(PageKey, u32)>,
    allocated: Vec<PageKey>,
    produced: HashSet<PageKey>,
}

impl Stage {
    pub fn production(&self) -> &[(PageKey, u32)] {
        &self.production
    }

    pub fn mark_produced(&mut self, key: PageKey) -> Result<(), ProductPagesError> {
        if !self.production.iter().any(|(staged, _)| *staged == key) {
            return Err(ProductPagesError::UnknownStagedPage);
        }
        self.produced.insert(key);
        Ok(())
    }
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
                    product.label,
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
            .collect::<Result<_, _>>()?;
        Ok(Self {
            extent: page_extent,
            descriptors: products,
            textures,
            slots: vec![None; usize::try_from(slots).expect("u32 fits usize")],
            resident: HashMap::new(),
            published: Vec::new(),
            stage_open: false,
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

    pub fn begin_stage(&mut self, keys: &[PageKey]) -> Result<Stage, ProductPagesError> {
        if self.stage_open {
            return Err(ProductPagesError::StageAlreadyOpen);
        }
        let mut unique = Vec::new();
        let mut seen = HashSet::with_capacity(keys.len());
        for &key in keys {
            if seen.insert(key) {
                unique.push(key);
            }
        }
        let published = self.published.iter().copied().collect::<HashMap<_, _>>();
        let missing = unique
            .iter()
            .filter(|key| !published.contains_key(key) && !self.resident.contains_key(key))
            .count();
        if missing > self.slots.iter().filter(|slot| slot.is_none()).count() {
            return Err(ProductPagesError::InsufficientSlots);
        }
        let mut selection = Vec::with_capacity(unique.len());
        let mut production = Vec::new();
        let mut allocated = Vec::new();
        for key in unique {
            if let Some(&slot) = published.get(&key) {
                selection.push((key, slot));
            } else {
                let existed = self.resident.contains_key(&key);
                let slot = self
                    .reserve(key)
                    .expect("capacity checked before reservation");
                if !existed {
                    allocated.push(key);
                }
                selection.push((key, slot));
                production.push((key, slot));
            }
        }
        self.stage_open = true;
        Ok(Stage {
            selection,
            production,
            allocated,
            produced: HashSet::new(),
        })
    }

    pub fn commit_stage(&mut self, stage: Stage) -> Result<(), ProductPagesError> {
        if stage.produced.len() != stage.production.len() {
            self.release_allocated(&stage.allocated);
            self.stage_open = false;
            return Err(ProductPagesError::UnproducedPages);
        }
        let selected = stage
            .selection
            .iter()
            .map(|(key, _)| *key)
            .collect::<HashSet<_>>();
        let retired = self
            .published
            .iter()
            .map(|(key, _)| *key)
            .filter(|key| !selected.contains(key))
            .collect::<Vec<_>>();
        for key in retired {
            self.release(key);
        }
        self.published = stage.selection;
        self.stage_open = false;
        Ok(())
    }

    pub fn abandon_stage(&mut self, stage: Stage) -> Result<(), ProductPagesError> {
        for key in stage.allocated {
            self.release(key);
        }
        self.stage_open = false;
        Ok(())
    }

    fn release_allocated(&mut self, allocated: &[PageKey]) {
        for &key in allocated {
            self.release(key);
        }
    }

    pub fn published(&self) -> &[(PageKey, u32)] {
        &self.published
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
