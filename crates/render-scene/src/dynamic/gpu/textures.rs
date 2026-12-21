//! Texture residency for the overlay's owned images and host-provided slots.
#[cfg(all(feature = "test-support", target_os = "linux"))]
use super::sampler_creation;
use super::{DynamicGpu, ExternalTexture, prepare_dynamic_texture};
use crate::dynamic::{DynamicError, gpu_work::upload_texture, sampling::create_sampler};
use crate::simulation::{UiOverlay, UiTarget};
use crate::texture::prepare_texture;
use std::{collections::HashMap, sync::Arc};
use wgpu::{Device, Sampler, Texture};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{SceneTexture, TextureSampler};

#[derive(Clone, Debug, Default)]
pub(super) struct OverlayTextureCache {
    samplers: HashMap<TextureSampler, Sampler>,
    transparent: Option<worldrunner_render_gpu::census::Tracked<Texture>>,
}

#[derive(Clone, Copy)]
pub(crate) struct OverlayImages<'a> {
    pub overlay: &'a UiOverlay,
    pub targets: &'a [UiTarget],
    pub atlas: Option<&'a Texture>,
    pub previous: Option<(&'a UiOverlay, &'a DynamicGpu)>,
}

enum StillImage<'a> {
    Resident(worldrunner_render_gpu::census::Tracked<Texture>),
    Upload(crate::texture::PreparedTexture<'a>),
}

pub(crate) struct OverlayImagePlan<'a> {
    images: OverlayImages<'a>,
    stills: Vec<StillImage<'a>>,
    streams: super::stream_images::StreamPlan<'a>,
    pub writes_planes: bool,
}

impl DynamicGpu {
    /// Chooses stream slots too, so `StreamImagesBusy` is reported before anything is committed.
    /// `exclusive` is the installed overlay's geometry when nothing else holds it.
    pub(crate) fn plan_overlay_images<'a>(
        device: &Device,
        images: OverlayImages<'a>,
        residency: &super::StreamResidency,
        exclusive: Option<&Self>,
    ) -> Result<OverlayImagePlan<'a>, DynamicError> {
        let OverlayImages {
            overlay, previous, ..
        } = images;
        let writes_planes = residency.validate(&overlay.streams)?;
        let streams = residency.plan(
            &overlay.streams,
            exclusive.map(|gpu| gpu.stream_slots.as_slice()),
        )?;
        let slots = previous_slots(overlay, previous.map(|(source, _)| source));
        let stills = overlay
            .textures
            .iter()
            .zip(slots)
            .enumerate()
            .map(|(index, (source, previous_slot))| {
                let resident = previous_slot.zip(previous).and_then(|(slot, (plan, gpu))| {
                    let old = &plan.textures[slot];
                    (Arc::ptr_eq(source, old) || same_payload(source, old))
                        .then(|| gpu.textures[slot].clone())
                });
                if let Some(texture) = resident {
                    return Ok(StillImage::Resident(texture));
                }
                let texture = prepare_dynamic_texture(device, index, source)?;
                if texture.cube().is_some() {
                    return Err(DynamicError::DeviceLimit(
                        "overlay images require 2D textures",
                    ));
                }
                Ok(StillImage::Upload(texture))
            })
            .collect::<Result<_, _>>()?;
        Ok(OverlayImagePlan {
            images,
            stills,
            streams,
            writes_planes,
        })
    }

    /// Takes `residency` as it was when `plan` was made.
    pub(crate) fn stage_overlay_images(
        &mut self,
        device: &Device,
        authority: &SubmissionAuthority,
        plan: OverlayImagePlan<'_>,
        residency: &mut super::StreamResidency,
    ) -> Result<(), DynamicError> {
        let OverlayImages {
            overlay,
            targets,
            atlas,
            previous,
        } = plan.images;
        let mut cache = previous
            .map(|(_, gpu)| gpu.overlay_texture_cache.clone())
            .unwrap_or_default();
        for (source, still) in overlay.textures.iter().zip(plan.stills) {
            let texture = match still {
                StillImage::Resident(texture) => texture,
                StillImage::Upload(prepared) => upload_texture(device, authority, &prepared)?,
            };
            self.textures.push(texture);
            self.samplers.push(cache.sampler(device, source.sampler()));
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            self.sampler_creations
                .push(Some(sampler_creation(source.sampler())));
        }
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        self.capture_overlay_layer_stand_in(overlay);
        self.external = cache.resolve_targets(device, authority, &overlay.targets, targets);
        if let Some((slot, texture)) = overlay.layer.zip(atlas) {
            self.layer = Some(slot);
            self.overlay_atlas = Some(texture.clone());
        }
        self.overlay_texture_cache = cache;
        self.stream_slots = residency.stage(plan.streams);
        Ok(())
    }
}

fn same_payload(source: &SceneTexture, old: &SceneTexture) -> bool {
    #[cfg(all(test, feature = "test-support"))]
    PAYLOAD_COMPARISONS.set(PAYLOAD_COMPARISONS.get() + 1);
    source.payload() == old.payload()
}

#[cfg(all(test, feature = "test-support"))]
thread_local! {
    static PAYLOAD_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many resident-texture decisions `action` made by comparing texel payloads. Sharing an
/// allocation across overlays decides without one.
#[cfg(all(test, feature = "test-support"))]
pub(crate) fn count_payload_comparisons(action: impl FnOnce()) -> usize {
    PAYLOAD_COMPARISONS.set(0);
    action();
    PAYLOAD_COMPARISONS.take()
}

fn previous_slots(overlay: &UiOverlay, previous: Option<&UiOverlay>) -> Vec<Option<usize>> {
    let mut slots = vec![None; overlay.textures.len()];
    let Some(previous) = previous else {
        return slots;
    };
    for (&id, &index) in &overlay.texture_indices {
        slots[index] = previous.texture_indices.get(&id).copied();
    }
    if let Some(layer) = overlay.layer {
        slots[layer] = previous.layer;
    }
    slots
}

impl OverlayTextureCache {
    fn sampler(&mut self, device: &Device, source: TextureSampler) -> Sampler {
        self.samplers
            .entry(source)
            .or_insert_with(|| create_sampler(device, source))
            .clone()
    }

    fn resolve_targets(
        &mut self,
        device: &Device,
        authority: &SubmissionAuthority,
        ids: &[worldrunner_world_simulation::graphics::RenderTextureId],
        targets: &[UiTarget],
    ) -> Vec<ExternalTexture> {
        ids.iter()
            .map(|id| {
                let offered = targets
                    .iter()
                    .find(|target| target.id() == *id)
                    .and_then(|target| {
                        Some((
                            authority.census().track_texture(
                                worldrunner_render_gpu::census::ResourceClass::Texture,
                                "overlay target",
                                target.texture()?.clone(),
                            ),
                            target.sampler(),
                        ))
                    });
                let (texture, sampler) = offered.unwrap_or_else(|| {
                    let transparent = self
                        .transparent
                        .get_or_insert_with(|| transparent_texel(device, authority));
                    (transparent.clone(), TextureSampler::default())
                });
                ExternalTexture {
                    texture,
                    sampler: self.sampler(device, sampler),
                }
            })
            .collect()
    }
}

fn transparent_texel(
    device: &Device,
    authority: &SubmissionAuthority,
) -> worldrunner_render_gpu::census::Tracked<Texture> {
    use worldrunner_render_plan::{TexelFormat, TextureColorSpace};
    let texel = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![0; 4].into(),
    };
    let prepared = prepare_texture(&texel).expect("valid transparent texel");
    upload_texture(device, authority, &prepared).expect("transparent texel fits any device")
}
