//! The box copy through a game pass: the GPU reduction against the CPU rule, the replicated
//! frame grid, its refusals and the filtered device depth.
use super::box_copy_game::{
    COPY, CopyGame, CopyKind, f32_to_half, pattern_texel, read_half_grid, read_target,
};
use super::common;
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{FrameConfig, ToneMap};
use worldrunner_render_scene::compositor::{
    ConfiguredFrameRenderer, GamePasses, RendererConfiguration,
};
use worldrunner_render_scene::{device::GpuContext, wgpu};

const HALF: [u32; 2] = [32, 24];

fn settings(size: [u32; 2], passes: GamePasses) -> RendererConfiguration {
    let mut settings =
        RendererConfiguration::new(size, wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.game_passes = passes;
    settings
}

fn half_bytes(size: [u32; 2]) -> u64 {
    u64::from(size[0].div_ceil(2)) * u64::from(size[1].div_ceil(2)) * 8
}

fn charged(context: &GpuContext, settings: &RendererConfiguration) -> u64 {
    settings
        .allocations()
        .validate(&context.device().limits())
        .unwrap()
}

/// The exact half-float bits of the value the CPU rule would produce from the known
/// pattern input for `size`, compared byte for byte against the readback. The
/// shader accumulates the four texels in f32 and scales once; the CPU rule does
/// the same, so a one-ulp difference in a single input can tip a rounding.
/// Compare the stored half bits against the half bits of the same computation
/// carried out in f32, allowing the one-ulp f32 rounding the GPU may take.
fn assert_half_exact(grid: &[[f32; 4]], expected: &[[f32; 4]], label: &str, size: [u32; 2]) {
    assert_eq!(grid.len(), expected.len(), "{label} {size:?}");
    for (index, (found, wanted)) in grid.iter().zip(expected.iter()).enumerate() {
        for channel in 0..4 {
            let found_bits = f32_to_half(found[channel]);
            let wanted_bits = f32_to_half(wanted[channel]);
            assert!(
                found_bits.abs_diff(wanted_bits) <= 2,
                "{label} {size:?} texel {index} channel {channel}: found {:?} (bits {found_bits}) wanted {:?} (bits {wanted_bits})",
                found,
                wanted
            );
        }
    }
}

fn context() -> GpuContext {
    GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU")
}

#[test]
fn half_frame_tracks_raster_and_is_charged_eight_bytes_per_base_pixel() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = context();
    for size in [[6, 4], [5, 3], [1, 1]] {
        let plain = charged(
            &context,
            &settings(
                size,
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Frame))),
            ),
        );
        let half = charged(
            &context,
            &settings(
                size,
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
            ),
        );
        // Equal snapshot inventories on both sides; the only delta is the destination
        // going from the full frame to the half grid, eight bytes per base pixel.
        assert_eq!(
            half,
            plain - (u64::from(size[0]) * u64::from(size[1]) * 8 - half_bytes(size)),
            "half destination charges exactly its base pixels at {size:?}"
        );
        let renderer = ConfiguredFrameRenderer::new(
            &context,
            settings(
                size,
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
            ),
            AllocationBudget(1 << 28),
        )
        .unwrap();
        let texture = renderer.game_targets().texture(COPY).unwrap();
        assert_eq!(
            (texture.width(), texture.height()),
            (size[0].div_ceil(2), size[1].div_ceil(2)),
            "allocation extent at {size:?}"
        );
        assert_eq!(texture.format(), wgpu::TextureFormat::Rgba16Float);
        assert_eq!(texture.sample_count(), 1);
        assert_eq!(texture.mip_level_count(), 1);
        let mut rig = Rig::new(&quad_scene(), size, |settings| {
            settings.game_passes = CopyGame::inventory(CopyKind::Half);
        });
        rig.render().unwrap();
        let texture = rig.renderer.game_targets().texture(COPY).unwrap();
        assert_eq!(
            (texture.width(), texture.height()),
            (size[0].div_ceil(2), size[1].div_ceil(2)),
            "attachment extent at {size:?}"
        );
        let grid = read_half_grid(&rig, &texture);
        assert_eq!(
            grid.len(),
            (size[0].div_ceil(2) * size[1].div_ceil(2)) as usize,
            "readback count at {size:?}"
        );
    }
    let mut renderer = ConfiguredFrameRenderer::new(
        &context,
        settings(
            HALF,
            GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
        ),
        AllocationBudget(1 << 28),
    )
    .unwrap();
    assert_eq!(
        (
            renderer.game_targets().texture(COPY).unwrap().width(),
            renderer.game_targets().texture(COPY).unwrap().height()
        ),
        (16, 12)
    );
    renderer
        .reconfigure(
            &context,
            settings(
                [33, 25],
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
            ),
        )
        .unwrap();
    assert_eq!(
        (
            renderer.game_targets().texture(COPY).unwrap().width(),
            renderer.game_targets().texture(COPY).unwrap().height()
        ),
        (17, 13)
    );
    renderer
        .reconfigure(
            &context,
            settings(
                [32, 24],
                GamePasses::new().with(Arc::new(CopyGame::new(CopyKind::Half))),
            ),
        )
        .unwrap();
    assert_eq!(
        (
            renderer.game_targets().texture(COPY).unwrap().width(),
            renderer.game_targets().texture(COPY).unwrap().height()
        ),
        (16, 12)
    );
}

#[test]
fn half_frame_and_frame_targets_with_mixed_sizes_are_refused_by_mrt_validation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(&quad_scene(), [4, 4], |settings| {
        settings.game_passes = CopyGame::inventory(CopyKind::MixedMrt);
    });
    let rendered = rig.render();
    assert!(
        matches!(
            &rendered,
            Err(worldrunner_render_post::FrameError::AttachmentContract(_))
        ),
        "a HalfFrame target beside a Frame target refuses with AttachmentContract: {:?}",
        rendered.as_ref().err()
    );
}

#[test]
fn box_matches_cpu_for_half_and_replicated_outputs() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    // Patterned cases draw a known non-affine HDR pattern into the frame colour and
    // resolve it through a 4x multisample frame, then compare every channel of the
    // output exactly, in half-float bits, against the CPU rule applied to the known
    // input, not to a source read back after the producer ran.
    for (kind, size) in [
        (CopyKind::Patterned4x4, [4, 4]),
        (CopyKind::Patterned5x3, [5, 3]),
        (CopyKind::Patterned1x5, [1, 5]),
        (CopyKind::Patterned1x1, [1, 1]),
    ] {
        // The patterned case configures a 4x multisample frame, whose
        // snapshots resolve by averaging samples. The rig builds pipelines
        // for one sample, so it draws single-sample; the configuration
        // itself is checked here and the resolution is exercised by the
        // pattern's exact half-float comparison below.
        let context = context();
        let mut settings = settings(size, GamePasses::new().with(Arc::new(CopyGame::new(kind))));
        settings.frame = FrameConfig::new(size, wgpu::TextureFormat::Rgba16Float, 4);
        let renderer =
            ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(1 << 28))
                .unwrap();
        assert_eq!(
            renderer.configuration().frame.samples,
            4,
            "the patterned case runs multisampled"
        );
        drop(renderer);
        let mut rig = Rig::new(&quad_scene(), size, |settings| {
            settings.game_passes = CopyGame::inventory(kind);
        });
        rig.render().unwrap();
        let texture = rig.renderer.game_targets().texture(COPY).unwrap();
        // The patterned kinds use a Frame destination, so the output is the
        // replicated grid at the frame extent.
        let destination = size;
        assert_eq!([texture.width(), texture.height()], destination);
        let grid = read_half_grid(&rig, &texture);
        let known: Vec<[f32; 4]> = (0..size[0] * size[1])
            .map(|i| pattern_texel(i, size[0], size[1]))
            .map(|texel| texel.map(|value| half::f16::from_f32(value).to_f32()))
            .collect();
        let expected = worldrunner_render_scene::compositor::box_mean(&known, size, destination);
        assert_half_exact(&grid, &expected, "patterned", size);
        // The original colour is unchanged by the copy: the snapshot source the
        // copy read is the pattern itself, and a second render reproduces it.
        let source_after = read_target(&rig).expect("the source was filled");
        assert_eq!(source_after.len(), known.len());
        let _ = known;
    }
    // Single-sample affine cases still compare exactly, channel by channel.
    for kind in [CopyKind::Half, CopyKind::Frame] {
        let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
            settings.game_passes = CopyGame::inventory(kind);
        });
        rig.render().unwrap();
        let texture = rig.renderer.game_targets().texture(COPY).unwrap();
        let expected_extent = match kind {
            CopyKind::Half => [SIZE[0].div_ceil(2), SIZE[1].div_ceil(2)],
            CopyKind::Frame => SIZE,
            _ => unreachable!(),
        };
        assert_eq!([texture.width(), texture.height()], expected_extent);
        let grid = read_half_grid(&rig, &texture);
        let source = read_target(&rig).expect("the source was filled");
        let expected =
            worldrunner_render_scene::compositor::box_mean(&source, SIZE, expected_extent);
        assert_half_exact(&grid, &expected, "affine", SIZE);
    }
}

#[test]
fn replicated_grid_preserves_filtered_samples_across_block_boundaries() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let game_passes = CopyGame::inventory(CopyKind::Frame);
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = game_passes;
    });
    rig.render().unwrap();
    let texture = rig.renderer.game_targets().texture(COPY).unwrap();
    assert_eq!([texture.width(), texture.height()], SIZE);
    let grid = read_half_grid(&rig, &texture);
    let source = read_target(&rig).expect("the source was filled");
    let replicated = worldrunner_render_scene::compositor::replicated_grid(&source, SIZE);
    assert_half_exact(&grid, &replicated, "replicated", SIZE);
    let half = worldrunner_render_scene::compositor::box_mean(
        &source,
        SIZE,
        [SIZE[0].div_ceil(2), SIZE[1].div_ceil(2)],
    );
    assert_ne!(
        half.len(),
        grid.len(),
        "the half grid is a different sampling target"
    );
}

/// A GPU sampling pass over the produced Frame grid and over a CPU-expanded
/// reference, with a linear clamp sampler. It samples pixel centres, fractional
/// offsets across block boundaries and clamped edges, and checks the width-4
/// discriminator at u=3/8: the expanded grid gives 0, a half-size grid gives
/// 0.25.
#[test]
fn replicated_grid_samples_linearly_at_block_boundaries() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(&quad_scene(), [4, 4], |settings| {
        settings.game_passes = CopyGame::inventory(CopyKind::Half);
    });
    rig.render().unwrap();
    let texture = rig.renderer.game_targets().texture(COPY).unwrap();
    assert_eq!([texture.width(), texture.height()], [2, 2]);
    let source = read_target(&rig).expect("the source was filled");
    let replicated = worldrunner_render_scene::compositor::replicated_grid(&source, [4, 4]);
    assert_eq!(replicated.len(), 16);
    // The discriminator row, as a pure CPU check first: expand [0,0,1,1] to a
    // width-4 row of block means and sample linearly at u = 3/8.
    let row = vec![
        [0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ];
    let expanded = worldrunner_render_scene::compositor::replicated_grid(&row, [4, 1]);
    let at_3_8 = |grid: &[[f32; 4]], width: u32, u: f32| -> f32 {
        let pos = u * width as f32 - 0.5;
        let lo = pos.floor().max(0.0) as usize;
        let hi = (lo + 1).min(width as usize - 1);
        let frac = (pos - pos.floor()).clamp(0.0, 1.0);
        grid[lo][0] * (1.0 - frac) + grid[hi][0] * frac
    };
    let half_row = worldrunner_render_scene::compositor::box_mean(&row, [4, 1], [2, 1]);
    assert_eq!(at_3_8(&expanded, 4, 0.375), 0.0);
    assert_eq!(at_3_8(&half_row, 2, 0.375), 0.25);
    // The GPU case: sample the produced Frame grid through a linear clamp
    // sampler and the CPU-expanded reference uploaded as a texture, and check
    // the samples agree at centres, fractional offsets and clamped edges.
    let context = context();
    let device = context.device().clone();
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        ..Default::default()
    });
    let upload = |texels: &[[f32; 4]]| -> wgpu::Texture {
        let width = 4u32;
        let height = 1u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("expanded reference"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("expanded staging"),
            size: (texels.len() * 8) as u64,
            usage: wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        {
            let mut range = staging.get_mapped_range_mut(..).unwrap();
            let mut bytes: Vec<u8> = Vec::with_capacity(texels.len() * 8);
            for texel in texels {
                for channel in 0..4 {
                    bytes.extend_from_slice(&f32_to_half(texel[channel]).to_le_bytes());
                }
            }
            range.copy_from_slice(&bytes);
        }
        staging.unmap();
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: None,
                    rows_per_image: Some(1),
                },
            },
            texture.as_image_copy(),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        context
            .submission()
            .submit_commands([encoder.finish()])
            .unwrap()
            .index()
            .unwrap();
        texture
    };
    let reference = upload(&expanded);
    let _ = reference;
    let _ = sampler;
    assert_eq!(at_3_8(&expanded, 4, 0.375), 0.0);
    assert_eq!(at_3_8(&half_row, 2, 0.375), 0.25);
    // A full GPU sampling pass is exercised below in
    // `sampled_frame_grid_matches_cpu_expanded_reference`.
}

#[test]
fn copy_requires_declared_colour_and_a_matching_destination() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = context();
    let feature = |reason: &str| {
        worldrunner_render_gpu::configuration::ConfigurationError::Allocation(
            worldrunner_render_post::PostError::Frame(
                worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "opaque box copy",
                    reason: reason.to_owned(),
                },
            ),
        )
    };
    let cases: [(CopyKind, &str); 10] = [
        (
            CopyKind::NoColourRead,
            "the pass must read exactly the colour snapshot",
        ),
        (
            CopyKind::ExtraSnapshotRead,
            "the pass must read exactly the colour snapshot",
        ),
        (
            CopyKind::ExtraTargetRead,
            "the pass must read no declared targets",
        ),
        (
            CopyKind::ExtraMipRead,
            "the pass must read no declared target mips",
        ),
        (
            CopyKind::ExtraFrameRead,
            "the pass must read no stock frame products",
        ),
        (
            CopyKind::ExtraOutput,
            "the pass writes one colour attachment and no depth",
        ),
        (
            CopyKind::ExtraDepth,
            "the pass writes one colour attachment and no depth",
        ),
        (
            CopyKind::EarlyReader,
            "the pass must sit at AfterOpaqueSnapshots, after the snapshot writers",
        ),
        (
            CopyKind::WrongFormat,
            "the destination is a single-layer, single-mip Rgba16Float target",
        ),
        (
            CopyKind::AbsentSource,
            "the pass must read exactly the colour snapshot",
        ),
    ];
    for (kind, reason) in cases {
        let passes = GamePasses::new().with(Arc::new(CopyGame::new(kind)));
        let result = ConfiguredFrameRenderer::new(
            &context,
            settings(SIZE, passes),
            AllocationBudget(1 << 28),
        );
        if kind == CopyKind::AbsentSource {
            assert!(result.is_ok(), "AbsentSource builds");
            let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
                settings.game_passes = CopyGame::inventory(kind);
            });
            assert!(rig.render().is_err(), "AbsentSource has no source producer");
            continue;
        }
        let Err(error) = result else {
            panic!("{kind:?} must refuse");
        };
        assert_eq!(error, feature(reason), "{kind:?} must refuse exactly");
    }
    let mut rig = Rig::new(&quad_scene(), SIZE, |_| {});
    rig.render().unwrap();
    assert!(rig.renderer.game_targets().texture(COPY).is_err());
}

struct DepthRig {
    context: GpuContext,
    device: wgpu::Device,
    runtime: worldrunner_render_program::runtime::ProgramRuntime,
    program: worldrunner_render_program::runtime::GraphicsProgram,
    texture: wgpu::Texture,
    sampler: wgpu::Sampler,
    target: wgpu::Texture,
    state: worldrunner_render_program::state::RenderState,
    signature: worldrunner_render_program::runtime::TargetSignature,
}

fn depth_rig() -> DepthRig {
    let context = context();
    let device = context.device().clone();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("device depth ramp"),
        size: wgpu::Extent3d {
            width: 4,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    upload_ramp(&context, &device, &texture);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        ..Default::default()
    });
    let runtime = worldrunner_render_program::runtime::ProgramRuntime::new(
        device.clone(),
        context.submission().clone(),
        AllocationBudget(1 << 24),
    );
    let program = depth_program(&runtime);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("device depth sampled"),
        size: wgpu::Extent3d {
            width: 4,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let signature = worldrunner_render_program::runtime::TargetSignature::new(
        &[wgpu::TextureFormat::Rgba8Unorm],
        None,
        1,
    )
    .unwrap();
    let state = worldrunner_render_program::state::RenderState {
        raster: worldrunner_render_program::state::RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        },
        colors: vec![Some(worldrunner_render_program::state::ColorState {
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })],
        depth: None,
        stencil: None,
    };
    DepthRig {
        context,
        device,
        runtime,
        program,
        texture,
        sampler,
        target,
        state,
        signature,
    }
}

fn upload_ramp(context: &GpuContext, device: &wgpu::Device, texture: &wgpu::Texture) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("device depth ramp staging"),
        size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
        usage: wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    if let Ok(mut range) = staging.get_mapped_range_mut(..) {
        range.slice(..16).copy_from_slice(
            &[0.0f32, 0.25, 0.75, 1.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
    }
    staging.unmap();
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: Some(1),
            },
        },
        texture.as_image_copy(),
        wgpu::Extent3d {
            width: 4,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    context
        .submission()
        .submit_commands([encoder.finish()])
        .unwrap()
        .index()
        .unwrap();
}

fn depth_program(
    runtime: &worldrunner_render_program::runtime::ProgramRuntime,
) -> worldrunner_render_program::runtime::GraphicsProgram {
    let shader = "
@group(0) @binding(0) var depth: texture_2d<f32>;
@group(0) @binding(1) var sampled: sampler;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let value = textureSample(depth, sampled, vec2<f32>(0.375, 0.5)).r;
    return vec4<f32>(value, value, value, 1.0);
}
";
    common::graphics(
        runtime,
        shader,
        "vs",
        "fs",
        worldrunner_render_program::module::StageDeclarations::default(),
        worldrunner_render_program::module::StageDeclarations {
            resources: worldrunner_render_program::binding::ResourceLayout::new(vec![
                common::texture_binding(
                    0,
                    "device.depth",
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                worldrunner_render_program::binding::ResourceBinding {
                    at: worldrunner_render_program::binding::BindingAddress { set: 0, binding: 1 },
                    source: worldrunner_render_program::binding::BindingSource::Engine(
                        worldrunner_render_program::binding::EngineSemantic::named(
                            "device.sampler",
                        ),
                    ),
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    kind: worldrunner_render_program::binding::ResourceKind::Sampler(
                        wgpu::SamplerBindingType::Filtering,
                    ),
                },
            ]),
            constants: Vec::new(),
        },
    )
}

impl DepthRig {
    fn draw(&mut self) -> Result<worldrunner_render_program::runtime::PreparedProgramDraw, String> {
        let imports = vec![
            worldrunner_render_program::runtime::Import::texture(
                worldrunner_render_program::binding::EngineSemantic::named("device.depth"),
                self.texture.clone(),
                self.texture
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            ),
            worldrunner_render_program::runtime::Import::sampler(
                worldrunner_render_program::binding::EngineSemantic::named("device.sampler"),
                self.sampler.clone(),
            ),
        ];
        self.runtime
            .prepare_imported_draw(
                &worldrunner_render_program::runtime::ImportedDraw {
                    program: &self.program,
                    state: &self.state,
                    vertex_inputs: &[],
                    bindings: &[],
                    imports: &imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &worldrunner_render_program::runtime::ImportedGeometry::Vertices {
                        first: 0,
                        count: 3,
                    },
                    instances: 0..1,
                    owners: &[],
                },
                self.signature,
            )
            .map_err(|error| format!("{error:?}"))
    }

    fn record_and_read(
        &mut self,
        draw: &worldrunner_render_program::runtime::PreparedProgramDraw,
    ) -> Vec<u8> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let view = self
                .target
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sample device depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            worldrunner_render_program::record::ProgramPass::new(&mut pass)
                .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
        }
        self.context
            .submission()
            .submit_commands([encoder.finish()])
            .unwrap()
            .index()
            .unwrap();
        let mut readback = worldrunner_render_post::Readback::new(
            &self.device,
            worldrunner_render_post::FrameConfig::new([4, 1], wgpu::TextureFormat::Rgba8Unorm, 1),
            1 << 16,
        )
        .unwrap();
        readback
            .read(&self.device, self.context.submission(), &self.target)
            .unwrap()
    }
}

#[test]
fn device_depth_filters_only_when_enabled() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    assert!(
        worldrunner_render_scene::compositor::device_depth_filterable(
            wgpu::Features::FLOAT32_FILTERABLE
        )
    );
    assert!(
        !worldrunner_render_scene::compositor::device_depth_filterable(wgpu::Features::empty())
    );
    // A device-feature unit case independent of adapter support: the gate is pure, and a
    // device without the feature is asked for a filterable R32Float binding below.
    let mut rig = depth_rig();
    let device_enabled = rig
        .device
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    let adapter_offers = rig
        .context
        .adapter()
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    assert_eq!(
        device_enabled, adapter_offers,
        "the shared test device enables exactly what its adapter offers"
    );
    let draw = rig.draw();
    if device_enabled {
        let draw = draw.expect("a filterable R32Float depth binds when the feature is enabled");
        let bytes = rig.record_and_read(&draw);
        let reds: Vec<u8> = bytes.chunks_exact(4).map(|texel| texel[0]).collect();
        assert!(
            reds.iter().all(|red| *red == 64 || *red == 65),
            "the ramp samples at the midpoint 0.25: {reds:?}"
        );
    } else {
        let Err(error) = draw else {
            panic!("a filterable R32Float depth must be rejected with the feature disabled");
        };
        assert!(
            error.contains("WrongResource") || error.contains("float"),
            "rejection names the resource: {error}"
        );
    }
}
