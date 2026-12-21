use super::{DrawError, RenderScene, empty_texture};
use std::collections::BTreeMap;
use worldrunner_render_plan::{SceneMaterial, TextureHandle};

#[derive(Clone, Copy)]
pub(super) enum Channel {
    Albedo,
    Normal,
    Surface,
}

pub(super) const CHANNELS: [Channel; 3] = [Channel::Albedo, Channel::Normal, Channel::Surface];
const SHAPE_LIMIT: usize = 2;

// The layered forward pass with paired reflection receivers uses 17 sampled textures.
// Reserve three more for the extra arrays without taking slots away from existing effects.
const TWO_SHAPE_BUDGET: u32 = 20;

/// The first declaration of `decals_shapes.wgsl`: no object context text carries it before
/// `shader_source` composes decals.
pub(crate) const SHAPES_MARKER: &str =
    "@group(0) @binding(7) var scene_decal_albedo_second: texture_2d_array<f32>;";

pub(crate) fn extra_bindings(limits: &wgpu::Limits) -> impl Iterator<Item = (u32, &'static str)> {
    [
        (7, "scene.decals.albedo_second"),
        (8, "scene.decals.normal_second"),
        (9, "scene.decals.surface_second"),
    ]
    .into_iter()
    .filter(move |_| limits.max_sampled_textures_per_shader_stage >= TWO_SHAPE_BUDGET)
}

pub(crate) fn shader_source<'a>(
    source: &'a str,
    limits: &wgpu::Limits,
) -> std::borrow::Cow<'a, str> {
    if extra_bindings(limits).next().is_none() || !source.contains("fn scene_project_decals(") {
        return source.into();
    }
    let mut source = source.to_owned();
    for (channel, bit) in [("albedo", 21), ("normal", 22), ("surface", 23)] {
        let sample = format!("textureSampleGrad(scene_decal_{channel}, scene_decal_sampler, uv,");
        // The rewrite targets decals_sample.wgsl's samples (composed sources such as the terrain
        // program's carry it more than once); if that text changes, a silent no-op would sample
        // only the first shape array.
        assert!(
            source.contains(sample.as_str()),
            "decals_sample.wgsl must sample scene_decal_{channel} through `{sample}`"
        );
        source = source.replace(
            &sample,
            &format!("scene_sample_decal_{channel}((decal.selection.w >> {bit}u) & 1u, uv,"),
        );
    }
    source.push_str(include_str!("../../shader/decals_shapes.wgsl"));
    source.into()
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Slot {
    pub array: u32,
    pub layer: u32,
}

#[derive(Debug, Default)]
pub(super) struct ChannelPlan {
    layers: Vec<Vec<TextureHandle>>,
    slots: BTreeMap<u32, Slot>,
}

impl ChannelPlan {
    pub fn slot(&self, material: u32) -> Slot {
        self.slots.get(&material).copied().unwrap_or_default()
    }

    pub fn validate_device(&self, limits: &wgpu::Limits) -> Result<(), DrawError> {
        if self.layers.len() > 1 && extra_bindings(limits).next().is_none() {
            return Err(crate::frame::FrameError::UnsupportedEffect(
                "decal channel shape arrays exceed device texture-stage budget",
            )
            .into());
        }
        if self
            .layers
            .iter()
            .any(|array| array.len() > limits.max_texture_array_layers as usize)
        {
            return Err(crate::frame::FrameError::UnsupportedEffect(
                "decal channel array exceeds device layer limit",
            )
            .into());
        }
        Ok(())
    }

    pub fn view(&self, decals: &super::Decals, array: usize) -> wgpu::TextureView {
        let texture = if let Some(handles) = self.layers.get(array) {
            let layers: Vec<_> = handles
                .iter()
                .map(|handle| {
                    crate::texture::prepare_texture(
                        &decals.scene.resources().textures()[handle.raw() as usize],
                    )
                    .expect("validated decal channel")
                })
                .collect();
            crate::upload::upload_palette_array(
                &decals.device,
                &decals.authority,
                "decal shape array",
                &layers,
            )
            .expect("validated bounded decal array")
        } else {
            decals.authority.census().track_texture(
                worldrunner_render_gpu::census::ResourceClass::Texture,
                "empty decal array",
                empty_texture(&decals.device),
            )
        };
        super::array_view(&texture)
    }
}

impl Channel {
    fn handle(self, material: &SceneMaterial) -> Option<TextureHandle> {
        match self {
            Self::Albedo => Some(material.albedo()),
            Self::Normal => material.normal(),
            Self::Surface => material.roughness_metallic(),
        }
    }

    pub fn plan(self, scene: &RenderScene, materials: &[u32]) -> Result<ChannelPlan, DrawError> {
        let mut plan = ChannelPlan::default();
        let mut shapes = Vec::new();
        for &id in materials {
            let Some(handle) = self.handle(&scene.resources().materials()[id as usize]) else {
                continue;
            };
            let index = handle.raw() as usize;
            let texture = crate::texture::prepare_texture(&scene.resources().textures()[index])
                .map_err(|source| DrawError::Texture { index, source })?;
            if !self.supports(texture.format()) {
                return Err(crate::frame::FrameError::UnsupportedEffect(
                    "unsupported decal channel format",
                )
                .into());
            }
            let shape = (
                texture.format(),
                texture.width(),
                texture.height(),
                texture.mips().len(),
            );
            let array = match shapes.iter().position(|old| *old == shape) {
                Some(index) => index,
                None if shapes.len() < SHAPE_LIMIT => {
                    shapes.push(shape);
                    plan.layers.push(Vec::new());
                    shapes.len() - 1
                }
                None => {
                    return Err(crate::frame::FrameError::UnsupportedEffect(
                        "decal channel exceeds two texture shapes",
                    )
                    .into());
                }
            };
            let layers = &mut plan.layers[array];
            let layer = u32::try_from(layers.len()).expect("material handles are bounded")
                + u32::from(!matches!(self, Self::Albedo));
            if !matches!(self, Self::Albedo) && layer > u32::from(u8::MAX) {
                return Err(crate::frame::FrameError::UnsupportedEffect(
                    "decal optional channel exceeds 255 layers per shape",
                )
                .into());
            }
            layers.push(handle);
            plan.slots.insert(
                id,
                Slot {
                    array: u32::try_from(array).expect("two decal shape arrays"),
                    layer,
                },
            );
        }
        Ok(plan)
    }

    fn supports(self, format: wgpu::TextureFormat) -> bool {
        use wgpu::TextureFormat as F;
        match self {
            Self::Albedo => matches!(
                format,
                F::Rgba8Unorm
                    | F::Rgba8UnormSrgb
                    | F::Bgra8Unorm
                    | F::Bgra8UnormSrgb
                    | F::Bc1RgbaUnorm
                    | F::Bc1RgbaUnormSrgb
                    | F::Bc3RgbaUnorm
                    | F::Bc3RgbaUnormSrgb
            ),
            Self::Normal => matches!(format, F::Bc5RgUnorm | F::Rg8Unorm),
            Self::Surface => matches!(format, F::Bc1RgbaUnorm | F::Bc3RgbaUnorm | F::Rgba8Unorm),
        }
    }
}

#[cfg(test)]
mod shader_source_tests {
    use super::shader_source;

    fn composed() -> String {
        format!(
            "{}\n{}",
            include_str!("../../shader/decals.wgsl"),
            include_str!("../../shader/decals_sample.wgsl")
        )
    }

    fn two_shape_limits() -> wgpu::Limits {
        wgpu::Limits {
            max_sampled_textures_per_shader_stage: super::TWO_SHAPE_BUDGET,
            ..wgpu::Limits::default()
        }
    }

    #[test]
    fn every_channel_sample_is_routed_through_its_shape_switch() {
        let source = composed();
        let rewritten = shader_source(&source, &two_shape_limits());
        for (channel, bit) in [("albedo", 21), ("normal", 22), ("surface", 23)] {
            // Only the appended switch's default branch still samples the first array directly.
            let direct =
                format!("textureSampleGrad(scene_decal_{channel}, scene_decal_sampler, uv,");
            assert_eq!(rewritten.matches(direct.as_str()).count(), 1, "{channel}");
            assert!(rewritten.contains(&format!(
                "scene_sample_decal_{channel}((decal.selection.w >> {bit}u) & 1u, uv,"
            )));
        }
    }

    #[test]
    #[should_panic(expected = "must sample scene_decal_surface through")]
    fn a_changed_sample_site_fails_instead_of_sampling_one_array() {
        let source = composed().replace(
            "textureSampleGrad(scene_decal_surface, scene_decal_sampler, uv,",
            "textureSampleGrad(scene_decal_surface, scene_decal_sampler, (uv),",
        );
        let _ = shader_source(&source, &two_shape_limits());
    }
}

#[cfg(test)]
mod composed_twice_tests {
    #[test]
    fn a_source_carrying_the_decal_samples_twice_rewrites_both() {
        let source = format!(
            "{}\n{}\n{}",
            include_str!("../../shader/decals.wgsl"),
            include_str!("../../shader/decals_sample.wgsl"),
            include_str!("../../shader/decals_sample.wgsl")
        );
        let limits = wgpu::Limits {
            max_sampled_textures_per_shader_stage: super::TWO_SHAPE_BUDGET,
            ..wgpu::Limits::default()
        };
        let rewritten = super::shader_source(&source, &limits);
        assert_eq!(
            rewritten
                .matches("scene_sample_decal_albedo((decal.selection.w >> 21u) & 1u, uv,")
                .count(),
            2
        );
    }
}
