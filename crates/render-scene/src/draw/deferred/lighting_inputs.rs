//! The frame inputs a deferred lighting program reads beside the G-buffer: the shadow
//! cascades, the ambient occlusion and the specular environment. Each is imported under a
//! named engine semantic, so a lighting program names the ones it reads and the route fixes no
//! binding order. A frame without one of them imports a neutral stand-in under the same name:
//! cascades that light every point, occlusion that hides nothing and a black environment.
use worldrunner_render_gpu::census::{MemoryCensus, MemoryRefusal, ResourceClass, Tracked};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{Import, ImportTable};

use crate::compositor::{FrameEnvironment, FrameOcclusion, FrameShadows};

/// `texture_depth_2d_array`: the frame's shadow cascades, one layer per cascade, in the layout
/// the stock receivers sample. A neutral frame imports one layer at depth 1.
pub const SHADOW_CASCADES: &str = "scene.shadow_cascades";
/// `sampler_comparison`: the comparison sampler the stock receivers use with the cascades.
pub const SHADOW_SAMPLER: &str = "scene.shadow_sampler";
/// Uniform buffer of [`SHADOW_MATRICES_BYTES`] bytes, written every frame:
///
/// ```wgsl
/// struct ShadowMatrices {
///     view_projection: array<mat4x4<f32>, 4>, // clip from scene per cascade; zero when unused
///     depth_bias: vec4<f32>,
///     split_distance: vec4<f32>,               // metres of view depth
///     view_depth: vec4<f32>,                   // view depth = dot(view_depth, vec4(p, 1))
///     params: vec4<f32>,  // cascade count, strength, selection word, normal bias in metres
///     shape: vec4<f32>,   // near, blend, multiplier, fade out
/// }
/// ```
///
/// The selection word is 0 for coverage, 1 for camera distance and 2 for the recurrence. A
/// frame without shadows writes a cascade count and strength of zero.
pub const SHADOW_MATRICES: &str = "scene.shadow_matrices";
/// Size of the [`SHADOW_MATRICES`] uniform.
pub const SHADOW_MATRICES_BYTES: u64 = 336;
/// `texture_2d<f32>`, not filterable: the frame's ambient occlusion; red is visibility in
/// `[0, 1]`. Sample it at the normalised screen position. A neutral frame imports 1x1 of 1.
pub const SSAO: &str = "scene.ssao";
/// `texture_cube<f32>`: the frame's specular environment, every level. A neutral frame
/// imports a black 1x1 cube.
pub const SPECULAR_CUBE: &str = "scene.specular_cube";
/// Filtering sampler for [`SPECULAR_CUBE`]: trilinear, clamped to the edge.
pub const SPECULAR_SAMPLER: &str = "scene.specular_sampler";

/// What the frame lends the lighting pass. `None` imports the neutral stand-in.
#[derive(Clone, Debug, Default)]
pub(crate) struct LightingInputs {
    pub shadows: Option<FrameShadows>,
    pub occlusion: Option<FrameOcclusion>,
    pub environment: Option<FrameEnvironment>,
}

/// The views a prepared lighting set binds. A different view needs a new set.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct InputKey {
    shadows: Option<wgpu::TextureView>,
    occlusion: Option<wgpu::TextureView>,
    environment: Option<wgpu::TextureView>,
}

impl LightingInputs {
    pub(super) fn key(&self) -> InputKey {
        InputKey {
            shadows: self.shadows.as_ref().map(|input| input.depth.clone()),
            occlusion: self.occlusion.as_ref().map(|input| input.view.clone()),
            environment: self.environment.as_ref().map(|input| input.cube.clone()),
        }
    }
}

/// The engine's own lighting inputs: the matrices uniform, the specular sampler and the
/// neutral stand-ins. They outlive the prepared sets that import them.
#[derive(Debug)]
pub(super) struct InputResources {
    matrices: Tracked<wgpu::Buffer>,
    specular_sampler: wgpu::Sampler,
    cascades: (Tracked<wgpu::Texture>, wgpu::TextureView),
    compare: wgpu::Sampler,
    ssao: (Tracked<wgpu::Texture>, wgpu::TextureView),
    cube: (Tracked<wgpu::Texture>, wgpu::TextureView),
}

impl InputResources {
    pub(super) fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        authority: &SubmissionAuthority,
    ) -> Result<Self, MemoryRefusal> {
        let neutral = |name: &str, spec: &NeutralSpec<'_>| {
            neutral_texture(device, census, authority, name, spec)
        };
        Ok(Self {
            matrices: census.create_buffer(
                device,
                "deferred lighting matrices",
                ResourceClass::Uniform,
                &wgpu::BufferDescriptor {
                    label: Some("deferred shadow matrices"),
                    size: SHADOW_MATRICES_BYTES,
                    // Copied out only by readbacks of the frame's inputs.
                    usage: wgpu::BufferUsages::UNIFORM
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                },
            )?,
            specular_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("deferred specular sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            cascades: neutral(
                "deferred lighting neutral cascades",
                &NeutralSpec {
                    format: wgpu::TextureFormat::Depth16Unorm,
                    texel: &[0xff; 2],
                    layers: 1,
                    dimension: wgpu::TextureViewDimension::D2Array,
                },
            )?,
            compare: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("deferred neutral shadow sampler"),
                compare: Some(wgpu::CompareFunction::LessEqual),
                ..Default::default()
            }),
            ssao: neutral(
                "deferred lighting neutral ssao",
                &NeutralSpec {
                    format: wgpu::TextureFormat::R32Float,
                    texel: &1.0_f32.to_le_bytes(),
                    layers: 1,
                    dimension: wgpu::TextureViewDimension::D2,
                },
            )?,
            cube: neutral(
                "deferred lighting neutral cube",
                &NeutralSpec {
                    format: wgpu::TextureFormat::Rgba16Float,
                    texel: &[0; 8],
                    layers: 6,
                    dimension: wgpu::TextureViewDimension::Cube,
                },
            )?,
        })
    }

    /// Writes the frame's cascade data into the matrices uniform.
    pub(super) fn write(&self, authority: &SubmissionAuthority, inputs: &LightingInputs) {
        authority.write_buffer(&self.matrices, 0, &matrix_bytes(inputs.shadows.as_ref()));
    }

    /// Adds every lighting input to `table`, the frame's where it has one.
    pub(super) fn import(&self, table: &mut ImportTable, inputs: &LightingInputs) {
        let named = EngineSemantic::named;
        let (texture, view, compare) = inputs.shadows.as_ref().map_or_else(
            || (self.cascades.0.resource(), &self.cascades.1, &self.compare),
            |input| (input.texture.clone(), &input.depth, &input.sampler),
        );
        table.insert(Import::texture_array(
            named(SHADOW_CASCADES),
            texture,
            view.clone(),
        ));
        table.insert(Import::sampler(named(SHADOW_SAMPLER), compare.clone()));
        table.insert(Import::buffer(
            named(SHADOW_MATRICES),
            self.matrices.resource(),
        ));
        let (texture, view) = inputs.occlusion.as_ref().map_or_else(
            || (self.ssao.0.resource(), &self.ssao.1),
            |input| (input.texture.clone(), &input.view),
        );
        table.insert(Import::texture(named(SSAO), texture, view.clone()));
        let (texture, view) = inputs.environment.as_ref().map_or_else(
            || (self.cube.0.resource(), &self.cube.1),
            |input| (input.texture.clone(), &input.cube),
        );
        table.insert(Import::texture_view(
            named(SPECULAR_CUBE),
            texture,
            view.clone(),
            wgpu::TextureViewDimension::Cube,
        ));
        table.insert(Import::sampler(
            named(SPECULAR_SAMPLER),
            self.specular_sampler.clone(),
        ));
    }

    #[cfg(test)]
    pub(super) fn matrices(&self) -> &wgpu::Buffer {
        &self.matrices
    }
}

struct NeutralSpec<'a> {
    format: wgpu::TextureFormat,
    texel: &'a [u8],
    layers: u32,
    dimension: wgpu::TextureViewDimension,
}

/// A 1x1 texture of `layers` layers, each holding `texel`.
fn neutral_texture(
    device: &wgpu::Device,
    census: &MemoryCensus,
    authority: &SubmissionAuthority,
    owner: &str,
    spec: &NeutralSpec<'_>,
) -> Result<(Tracked<wgpu::Texture>, wgpu::TextureView), MemoryRefusal> {
    let NeutralSpec {
        format,
        texel,
        layers,
        dimension,
    } = *spec;
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: layers,
    };
    let texture = census.create_texture(
        device,
        owner,
        ResourceClass::Texture,
        &wgpu::TextureDescriptor {
            label: Some("deferred lighting neutral input"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
    )?;
    let bytes: Vec<u8> = (0..layers).flat_map(|_| texel.iter().copied()).collect();
    authority.write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(u32::try_from(texel.len()).expect("one texel")),
            rows_per_image: Some(1),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(dimension),
        ..Default::default()
    });
    Ok((texture, view))
}

/// The [`SHADOW_MATRICES`] uniform for `shadows`, zero cascades when there are none.
fn matrix_bytes(shadows: Option<&FrameShadows>) -> Vec<u8> {
    let cascades = shadows.map_or(&[][..], |input| &input.cascades[..]);
    let cascade = |index: usize| cascades.get(index);
    let mut values: Vec<f32> = (0..4)
        .flat_map(|i| cascade(i).map_or([0.0; 16], |c| c.view_projection.to_cols_array()))
        .collect();
    values.extend((0..4).map(|i| cascade(i).map_or(0.0, |c| c.depth_bias)));
    values.extend((0..4).map(|i| cascade(i).map_or(0.0, |c| c.split_distance)));
    match shadows {
        Some(input) => {
            #[expect(clippy::cast_precision_loss, reason = "at most four cascades")]
            let count = input.cascades.len().min(4) as f32;
            values.extend(input.view_depth.to_array());
            values.extend([
                count,
                input.strength,
                input.selection.uniform_word(),
                input.normal_bias_meters,
            ]);
            values.extend([input.near, input.blend, input.multiplier, input.fade_out]);
        }
        None => values.extend([0.0; 12]),
    }
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}
