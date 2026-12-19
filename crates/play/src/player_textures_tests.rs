//! The form a stored texture takes for a device with and without block compression.
use worldrunner_disunity_runtime::{PlayerTexture, TextureDimension};
use worldrunner_render_plan::{SceneTexture, TextureEncoding, simulation::SpriteTextures};

use super::{FIRST_PLAYER_TEXTURE, PlayerTextures};

const DXT1: u32 = 10;
const DXT5: u32 = 12;
const BC7: u32 = 25;
const SIDE: u32 = 64;

fn stored(format: u32, block_bytes: usize) -> PlayerTexture {
    let blocks = (SIDE / 4) as usize * (SIDE / 4) as usize;
    PlayerTexture {
        format,
        width: SIDE,
        height: SIDE,
        mips: 1,
        linear: false,
        generation: 1,
        distance_spread: 0,
        depth: 0,
        dimension: TextureDimension::D2,
        graphics_format: 0,
        bytes: vec![0; blocks * block_bytes],
    }
}

fn converted(mut textures: PlayerTextures, stored: &PlayerTexture) -> SceneTexture {
    let mut scene = SpriteTextures::default();
    textures.convert(FIRST_PLAYER_TEXTURE, stored, &mut scene);
    scene
        .textures
        .remove(&FIRST_PLAYER_TEXTURE)
        .map(std::sync::Arc::unwrap_or_clone)
        .expect("the texture converts")
}

fn blocks_device() -> PlayerTextures {
    PlayerTextures::for_features(wgpu::Features::TEXTURE_COMPRESSION_BC)
}

fn decoded_len() -> usize {
    (SIDE * SIDE * 4) as usize
}

fn assert_block_container(scene: &SceneTexture, compressed: usize) {
    let SceneTexture::Encoded {
        encoding: TextureEncoding::DdsContainer,
        bytes,
        ..
    } = scene
    else {
        panic!("expected a DDS container, got {scene:?}");
    };
    // The container adds a 148 byte header to the compressed level.
    assert_eq!(bytes.len(), 148 + compressed);
    assert!(bytes.len() < decoded_len());
}

fn assert_decoded(scene: &SceneTexture) {
    let SceneTexture::Texels { bytes, .. } = scene else {
        panic!("expected decoded texels, got {scene:?}");
    };
    assert_eq!(bytes.len(), decoded_len());
}

#[test]
fn a_device_with_block_compression_keeps_dxt5_and_dxt1_compressed() {
    assert_block_container(&converted(blocks_device(), &stored(DXT5, 16)), 4096);
    assert_block_container(&converted(blocks_device(), &stored(DXT1, 8)), 2048);
}

#[test]
fn a_device_without_block_compression_gets_decoded_texels() {
    let none = || PlayerTextures::for_features(wgpu::Features::empty());
    assert_decoded(&converted(none(), &stored(DXT5, 16)));
    assert_decoded(&converted(none(), &stored(DXT1, 8)));
    assert_decoded(&converted(PlayerTextures::default(), &stored(DXT5, 16)));
}

#[test]
fn bc7_is_decoded_on_every_device_because_its_blocks_cannot_be_turned_over() {
    let bc7 = stored(BC7, 16);
    assert_decoded(&converted(blocks_device(), &bc7));
    assert_decoded(&converted(PlayerTextures::default(), &bc7));
}
