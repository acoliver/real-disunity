//! Block-compressed textures uploaded as their blocks sample to the texels the CPU decoder
//! produces. Each format is blitted to a render texture twice, once uploaded as blocks and once
//! decoded to RGBA8 by the adapter's existing path, and the two images must be equal.
//!
//! The blocks are synthetic and every texel selects an endpoint (or, for BC7, the first or last
//! palette entry), so the decoded texels do not depend on how a device rounds interpolated
//! colours. The test does not establish that interpolated texels agree.

use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureSampler};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::{
    BLIT, blit_parameters, no_cull, variant,
};
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, shader as synthetic_shader,
};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, ShaderSource, TargetRef, TextureRef,
};

use super::super::adapter::{OffscreenAdapter, Settling, build};
use super::super::assets::{AssetError, Assets, texture_of};
use super::super::defaults::{ShaderFill, declared};
use super::super::frame::Settings;
use super::super::shaders::{LoadedShader, ShaderLoadError, ShaderSupply};
use super::gpu::{Rig, SIDE, Synthetic, shader, vector};
use super::support::{render_texture, world};

const TEXTURE: u64 = 1 << 40;

/// One 4x4 texture stored under [`TEXTURE`].
struct Stored(PlayerTexture);

impl Assets for Stored {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok((identity == TEXTURE && known != self.0.generation).then(|| self.0.clone()))
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

/// Whether the texel at `index` (row major in the block) takes the second palette entry: a
/// pattern that differs along both axes.
fn second(index: usize) -> bool {
    (index / 4 + index % 4) % 2 == 1
}

/// The 3-bit indices of an alpha block: 0 selects the first endpoint, 1 the second.
fn alpha_indices() -> u64 {
    (0..16).fold(0, |bits, texel| {
        bits | (u64::from(second(texel)) << (3 * texel))
    })
}

fn alpha_block(first: u8, last: u8) -> [u8; 8] {
    let mut block = [0; 8];
    block[0] = first;
    block[1] = last;
    block[2..].copy_from_slice(&alpha_indices().to_le_bytes()[..6]);
    block
}

/// A colour block of two opaque endpoints (the first greater than the second, so the four-colour
/// form) whose texels take one or the other.
fn colour_block(red: u16, blue: u16) -> [u8; 8] {
    let indices = (0..16).fold(0_u32, |bits, texel| {
        bits | (u32::from(second(texel)) << (2 * texel))
    });
    let mut block = [0; 8];
    block[0..2].copy_from_slice(&red.to_le_bytes());
    block[2..4].copy_from_slice(&blue.to_le_bytes());
    block[4..].copy_from_slice(&indices.to_le_bytes());
    block
}

/// A BC7 block of the mode with one subset, seven-bit endpoints with a shared extra low bit and
/// four-bit indices. The texels take the first endpoint (index 0) or the second (index 15).
fn bc7_block(first: [u8; 4], last: [u8; 4]) -> [u8; 16] {
    let mut bits = 1_u128 << 6;
    for channel in 0..4 {
        bits |= u128::from(first[channel] & 127) << (7 + channel * 14);
        bits |= u128::from(last[channel] & 127) << (14 + channel * 14);
    }
    // Both extra low bits set.
    bits |= 3 << 63;
    // The first index is an anchor and has three bits, so it must be 0; the others have four.
    let mut at = 65;
    for texel in 0..16 {
        let width = if texel == 0 { 3 } else { 4 };
        if second(texel) {
            bits |= 15 << at;
        }
        at += width;
    }
    bits.to_le_bytes()
}

fn rig(blocks: bool) -> Rig {
    let mut rig = Rig::new();
    let settings = Settings {
        light_modes: vec!["Alpha".to_owned()],
        ..Settings::default()
    };
    rig.adapter = OffscreenAdapter::with_supply(BlitShaders, settings).with_block_sources(blocks);
    rig
}

/// The target's texels after a plain blit of the stored texture.
fn blitted(rig: &mut Rig, stored: &PlayerTexture) -> Vec<u8> {
    blitted_with(rig, stored, "blit")
}

fn blitted_with(rig: &mut Rig, stored: &PlayerTexture, pass: &str) -> Vec<u8> {
    let mut world = world();
    let target = render_texture(&mut world, [SIDE, SIDE]);
    let blit = shader(&mut world, pass);
    let material = world.create_material(blit).unwrap();
    vector(&mut world, material, "_Tint", [1.0; 4]);
    world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Asset(TEXTURE),
            target: TargetRef::Render(target),
            material: Some(material),
            pass: 0,
        })
        .unwrap();
    let snapshot = GraphicsSnapshot::take(&mut world).unwrap();
    let mut adapted = rig.adapter.adapt(
        &snapshot,
        &Stored(stored.clone()),
        &mut super::super::adapter::Gpu {
            state: &mut rig.state,
            runtime: &mut rig.runtime,
        },
        false,
        &std::collections::BTreeMap::new(),
        Settling::Wait,
    );
    assert!(
        adapted.report.failures.is_empty(),
        "{:?}",
        adapted.report.failures
    );
    let mut operations = build(&mut rig.state, &mut rig.runtime, &rig.arena, &mut adapted).unwrap();
    let image = operations
        .read_back(super::super::ids::render_texture(target), 0, 0)
        .unwrap();
    rig.run(operations);
    image.bytes(&rig.device)
}

/// A texture of a generation no earlier one had, so the adapter reads it again.
fn stored(format: u32, linear: bool, bytes: &[u8]) -> PlayerTexture {
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    PlayerTexture {
        format,
        width: 4,
        height: 4,
        mips: 1,
        linear,
        generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        distance_spread: 0,
        depth: 0,
        dimension: worldrunner_disunity_runtime::TextureDimension::D2,
        graphics_format: 0,
        bytes: bytes.to_vec(),
    }
}

/// The stored bytes of one block for each format, with the two colours or levels it holds.
fn blocks() -> [(u32, &'static str, Vec<u8>); 4] {
    [
        (10, "DXT1", colour_block(0xF800, 0x001F).to_vec()),
        (
            12,
            "DXT5",
            [
                alpha_block(255, 64).as_slice(),
                &colour_block(0x07E0, 0xF81F),
            ]
            .concat(),
        ),
        (26, "BC4", alpha_block(200, 40).to_vec()),
        (
            25,
            "BC7",
            bc7_block([100, 30, 70, 127], [10, 90, 120, 40]).to_vec(),
        ),
    ]
}

#[test]
fn blocks_sample_to_the_texels_the_cpu_decoder_gives_for_dxt1_dxt5_bc4_and_bc7() {
    let mut as_blocks = rig(true);
    assert!(
        as_blocks
            .runtime
            .device()
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        "the adapter must offer block compression for this test"
    );
    let mut decoded = rig(false);
    for (format, name, bytes) in blocks() {
        for linear in [false, true] {
            let stored = stored(format, linear, &bytes);
            let from_blocks = blitted(&mut as_blocks, &stored);
            let from_rgba8 = blitted(&mut decoded, &stored);
            assert_eq!(from_blocks.len(), (SIDE * SIDE * 4) as usize);
            assert_eq!(from_blocks, from_rgba8, "{name}, linear {linear}");
            // The block holds two different colours, so the equality is not of a flat image.
            let distinct: std::collections::BTreeSet<_> = from_blocks.chunks(4).collect();
            assert_eq!(distinct.len(), 2, "{name} has two colours: {from_blocks:?}");
        }
    }
}

#[test]
fn a_texture_uploaded_as_blocks_takes_a_quarter_to_an_eighth_of_the_rgba8_storage() {
    for (format, name, bytes) in blocks() {
        // BC4 goes up as blocks only as data.
        let stored = stored(format, format == 26, &bytes);
        let (mut as_blocks, mut decoded) = (rig(true), rig(false));
        blitted(&mut as_blocks, &stored);
        blitted(&mut decoded, &stored);
        let held = (as_blocks.runtime.live_bytes(), decoded.runtime.live_bytes());
        // Both hold the same render texture; the texture itself is 64 bytes decoded and one
        // block (8 or 16 bytes) as blocks.
        let block = bytes.len().min(16) as u64;
        assert_eq!(held.1 - held.0, 64 - block, "{name}: {held:?}");
    }
}

struct BlitShaders;

impl ShaderSupply for BlitShaders {
    fn load(&mut self, source: &ShaderSource) -> Result<LoadedShader, ShaderLoadError> {
        if source.file != "authored_lod" {
            return Synthetic.load(source);
        }
        let shader = lod_pass();
        let texture_defaults = declared(&shader.shader);
        let program = ProgramShader::new(shader.shader, shader.chunks).unwrap();
        Ok(LoadedShader {
            passes: program.pass_count(),
            program,
            queue: 2000,
            texture_defaults,
            declared_defaults: Vec::new(),
            fill: ShaderFill::default(),
        })
    }
}

/// A blit that compares the base level on the left with authored mip 2 on the right.
fn lod_pass() -> SyntheticShader {
    let wgsl = super::player_stage::player_stage(BLIT).replace(
        "textureSample(main_tex, main_sampler, in.uv) * material.tint",
        "textureSampleLevel(main_tex, main_sampler, in.uv, select(0.0, 2.0, in.uv.x >= 0.5)) * material.tint",
    );
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], &wgsl, "fs_main", blit_parameters("_MainTex"))],
        }],
    ))
}

fn mipped(format: u32, linear: bool, bytes: &[u8]) -> PlayerTexture {
    PlayerTexture {
        mips: 3,
        ..stored(format, linear, bytes)
    }
}

fn gpu_texture(rig: &mut Rig, stored: &PlayerTexture, blocks: bool) -> wgpu::Texture {
    let id = TextureId(TEXTURE);
    let source = texture_of(id, stored, None, blocks).unwrap();
    rig.state.set_texture(&mut rig.runtime, &source).unwrap();
    let handle = rig.state.texture_handle(id).unwrap();
    rig.runtime.gpu_texture(handle).unwrap()
}

#[test]
fn authored_2d_mips_upload_with_their_linear_or_srgb_format() {
    use wgpu::TextureFormat as Format;
    let mut rig = Rig::new();
    for (format, len, linear, srgb) in [
        (4, 84, Format::Rgba8Unorm, Format::Rgba8UnormSrgb),
        (10, 24, Format::Bc1RgbaUnorm, Format::Bc1RgbaUnormSrgb),
        (12, 48, Format::Bc3RgbaUnorm, Format::Bc3RgbaUnormSrgb),
        (25, 48, Format::Bc7RgbaUnorm, Format::Bc7RgbaUnormSrgb),
    ] {
        for (is_linear, expected) in [(true, linear), (false, srgb)] {
            let texture = gpu_texture(&mut rig, &mipped(format, is_linear, &vec![0; len]), true);
            assert_eq!(
                (texture.mip_level_count(), texture.format()),
                (3, expected),
                "format {format}"
            );
        }
    }
    for (format, len, expected) in [(24, 48, Format::Bc6hRgbUfloat), (26, 24, Format::Bc4RUnorm)] {
        let texture = gpu_texture(&mut rig, &mipped(format, true, &vec![0; len]), true);
        assert_eq!(
            (texture.mip_level_count(), texture.format()),
            (3, expected),
            "format {format}"
        );
    }
}

#[test]
fn an_explicit_lod_samples_the_authored_2d_mip_instead_of_the_base() {
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    let rgba = [red.repeat(16), green.repeat(4), blue.to_vec()].concat();
    let bc1 = [0xF800_u16, 0x07E0, 0x001F]
        .into_iter()
        .flat_map(|color| colour_block(color, color))
        .collect::<Vec<_>>();
    let expected = [red.repeat(2), blue.repeat(2)].concat();
    for (blocks, stored) in [
        (true, mipped(4, false, &rgba)),
        (true, mipped(10, false, &bc1)),
        (false, mipped(10, false, &bc1)),
    ] {
        let pixels = blitted_with(&mut rig(blocks), &stored, "authored_lod");
        assert_eq!(
            &pixels[..expected.len()],
            &expected,
            "format {}, blocks {blocks}",
            stored.format
        );
    }
}

#[test]
fn a_bc6h_texture_keeps_its_authored_mip_chain_as_unsigned_float_blocks() {
    // 8x4 texels are two 16-byte blocks; the stored bytes go on with the one block of the next level.
    let bytes: Vec<u8> = (0..48).collect();
    let mut stored = stored(24, true, &bytes);
    (stored.width, stored.height, stored.mips) = (8, 4, 2);
    let made = texture_of(TextureId(3), &stored, None, false).unwrap();
    assert_eq!((made.size, made.graphics_format), ([8, 4], 106));
    assert_eq!(made.mips, 2);
    assert_eq!(made.bytes, bytes);
    stored.mips = 0;
    let base_only = texture_of(TextureId(3), &stored, None, false).unwrap();
    assert_eq!(base_only.mips, 1);
    assert_eq!(base_only.bytes, bytes[..32]);
    assert!(made.sampler.is_none());
}

#[test]
fn a_bc6h_texture_cut_short_of_its_base_level_is_an_error() {
    let mut stored = stored(24, true, &[0; 31]);
    (stored.width, stored.height) = (8, 4);
    let error = texture_of(TextureId(3), &stored, None, false).unwrap_err();
    assert!(
        matches!(
            error,
            crate::textures::PlayerTextureError::Short {
                needed: 32,
                actual: 31,
                ..
            }
        ),
        "{error}"
    );
}

/// A stored block texture of `width` by `height` texels with `bytes`.
fn blocks_of(
    format: u32,
    linear: bool,
    (width, height): (u32, u32),
    bytes: &[u8],
) -> PlayerTexture {
    PlayerTexture {
        width,
        height,
        ..stored(format, linear, bytes)
    }
}

#[test]
fn dxt1_dxt5_bc4_and_bc7_keep_their_blocks_in_the_colour_space_they_are_stored_in() {
    // This record declares one level; surplus bytes do not make another level.
    let cases = [
        (10, 8, [(false, 96), (true, 97)]),
        (12, 16, [(false, 100), (true, 101)]),
        (25, 16, [(false, 108), (true, 109)]),
        // BC4 has no sRGB form: a data texture goes up as blocks, a colour one is decoded.
        (26, 8, [(false, 4), (true, 102)]),
    ];
    for (format, block, spaces) in cases {
        for (linear, code) in spaces {
            let bytes: Vec<u8> = (0..u8::try_from(block * 2).unwrap()).collect();
            let stored = blocks_of(format, linear, (4, 4), &bytes);
            let made = texture_of(TextureId(1), &stored, None, true).unwrap();
            assert_eq!(
                (made.size, made.graphics_format),
                ([4, 4], code),
                "format {format} linear {linear}"
            );
            if code == 4 {
                assert_eq!(made.bytes.len(), 4 * 4 * 4, "format {format} decoded");
            } else {
                assert_eq!(made.bytes, bytes[..block], "format {format}");
            }
        }
    }
}

#[test]
fn a_block_texture_is_decoded_when_blocks_are_not_wanted_or_its_sides_are_not_whole_blocks() {
    let bytes = [0; 16 * 4];
    let stored = blocks_of(12, false, (4, 4), &bytes);
    let decoded = texture_of(TextureId(1), &stored, None, false).unwrap();
    assert_eq!(
        (decoded.graphics_format, decoded.bytes.len()),
        (4, 4 * 4 * 4)
    );
    // A 6x4 texture has two blocks across but is not a multiple of four wide.
    let stored = blocks_of(12, false, (6, 4), &bytes);
    let decoded = texture_of(TextureId(1), &stored, None, true).unwrap();
    assert_eq!(
        (decoded.graphics_format, decoded.bytes.len()),
        (4, 6 * 4 * 4)
    );
}

#[test]
fn a_block_texture_cut_short_of_its_base_level_is_an_error_by_its_name() {
    let stored = blocks_of(25, false, (8, 4), &[0; 31]);
    let error = texture_of(TextureId(1), &stored, None, true).unwrap_err();
    assert!(
        matches!(
            error,
            crate::textures::PlayerTextureError::Short {
                format: "BC7",
                needed: 32,
                actual: 31,
                ..
            }
        ),
        "{error}"
    );
}
