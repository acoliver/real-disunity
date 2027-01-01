//! The form a stored texture takes for a device with and without block compression.
use std::{collections::BTreeSet, sync::Arc};

use worldrunner_disunity_runtime::{PlayerTexture, TextureDimension, TextureSampler};
use worldrunner_render_plan::{
    SceneTexture, TextureEncoding, TextureFilter, TextureSampler as SceneSampler, TextureWrap,
    simulation::SpriteTextures,
};

use super::{FIRST_PLAYER_TEXTURE, PlayerTextures};

fn stored_sampler(generation: u64, wrap: [u32; 3], filter: u32) -> TextureSampler {
    TextureSampler {
        generation,
        wrap_u: wrap[0],
        wrap_v: wrap[1],
        wrap_w: wrap[2],
        filter,
        aniso_level: 1,
        mip_bias: 0.0,
    }
}

fn sampler_of(scene: &SpriteTextures) -> SceneSampler {
    scene
        .textures
        .get(&FIRST_PLAYER_TEXTURE)
        .expect("the texture converts")
        .sampler()
}

fn convert_with_sampler(
    player: &mut PlayerTextures,
    stored: &PlayerTexture,
    sampler: Option<TextureSampler>,
    scene: &mut SpriteTextures,
) {
    player.convert(FIRST_PLAYER_TEXTURE, stored, sampler.as_ref(), scene);
}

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
    textures.convert(FIRST_PLAYER_TEXTURE, stored, None, &mut scene);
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
fn a_stored_point_clamp_sampler_is_attached_to_the_scene_texture() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    convert_with_sampler(
        &mut player,
        &stored(DXT1, 8),
        Some(stored_sampler(1, [1, 1, 1], 0)),
        &mut scene,
    );
    assert_eq!(
        sampler_of(&scene),
        SceneSampler {
            filter: TextureFilter::Point,
            wrap_u: TextureWrap::Clamp,
            wrap_v: TextureWrap::Clamp,
        }
    );
}

#[test]
fn a_stored_bilinear_mirror_sampler_is_attached_to_the_scene_texture() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    convert_with_sampler(
        &mut player,
        &stored(DXT1, 8),
        Some(stored_sampler(1, [2, 3, 2], 1)),
        &mut scene,
    );
    assert_eq!(
        sampler_of(&scene),
        SceneSampler {
            filter: TextureFilter::Bilinear,
            wrap_u: TextureWrap::Mirror,
            wrap_v: TextureWrap::Mirror,
        }
    );
}

#[test]
fn a_filter_change_alone_updates_the_sampler_and_reports_the_texture_changed() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    let texture = stored(DXT1, 8);
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [0, 0, 0], 0)),
        &mut scene,
    );
    assert_eq!(
        player.take_changed(),
        BTreeSet::from([FIRST_PLAYER_TEXTURE])
    );
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(2, [0, 0, 0], 1)),
        &mut scene,
    );
    assert_eq!(
        player.take_changed(),
        BTreeSet::from([FIRST_PLAYER_TEXTURE])
    );
    assert_eq!(sampler_of(&scene).filter, TextureFilter::Bilinear);
}

#[test]
fn an_unchanged_sampler_reports_nothing_changed() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    let texture = stored(DXT1, 8);
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [0, 0, 0], 0)),
        &mut scene,
    );
    player.take_changed();
    player.refresh_one(
        FIRST_PLAYER_TEXTURE,
        None,
        Some(stored_sampler(1, [0, 0, 0], 0)),
        &mut scene,
    );
    assert_eq!(player.take_changed(), BTreeSet::new());
    assert_eq!(sampler_of(&scene).filter, TextureFilter::Point);
}

#[test]
fn a_texture_released_and_shown_again_keeps_its_sampler() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    let texture = stored(DXT1, 8);
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [1, 1, 1], 0)),
        &mut scene,
    );
    player.take_changed();
    player.release_unless_drawn(&BTreeSet::new(), &mut scene);
    assert!(scene.textures.is_empty());
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [1, 1, 1], 0)),
        &mut scene,
    );
    assert_eq!(
        sampler_of(&scene),
        SceneSampler {
            filter: TextureFilter::Point,
            wrap_u: TextureWrap::Clamp,
            wrap_v: TextureWrap::Clamp,
        }
    );
    assert_eq!(
        player.take_changed(),
        BTreeSet::from([FIRST_PLAYER_TEXTURE])
    );
}

#[test]
fn refresh_rewraps_a_sampler_only_change_and_reports_it_once() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    let texture = stored(DXT1, 8);
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [0, 0, 0], 0)),
        &mut scene,
    );
    player.take_changed();

    player.refresh_one(
        FIRST_PLAYER_TEXTURE,
        None,
        Some(stored_sampler(2, [0, 0, 0], 1)),
        &mut scene,
    );

    assert_eq!(sampler_of(&scene).filter, TextureFilter::Bilinear);
    assert_eq!(
        player.take_changed(),
        BTreeSet::from([FIRST_PLAYER_TEXTURE])
    );
}

#[test]
fn refresh_records_an_equal_sampler_generation_without_reporting_a_change() {
    let mut player = PlayerTextures::default();
    let mut scene = SpriteTextures::default();
    let texture = stored(DXT1, 8);
    convert_with_sampler(
        &mut player,
        &texture,
        Some(stored_sampler(1, [0, 0, 0], 0)),
        &mut scene,
    );
    player.take_changed();
    let held = Arc::clone(scene.textures.get(&FIRST_PLAYER_TEXTURE).unwrap());

    player.refresh_one(
        FIRST_PLAYER_TEXTURE,
        None,
        Some(stored_sampler(2, [0, 0, 0], 0)),
        &mut scene,
    );
    player.refresh_one(
        FIRST_PLAYER_TEXTURE,
        None,
        Some(stored_sampler(2, [0, 0, 0], 0)),
        &mut scene,
    );

    assert!(Arc::ptr_eq(
        &held,
        scene.textures.get(&FIRST_PLAYER_TEXTURE).unwrap()
    ));
    assert_eq!(player.take_changed(), BTreeSet::new());
    assert_eq!(player.sampler_generation(FIRST_PLAYER_TEXTURE), 2);
}

#[test]
fn bc7_is_decoded_on_every_device_because_its_blocks_cannot_be_turned_over() {
    let bc7 = stored(BC7, 16);
    assert_decoded(&converted(blocks_device(), &bc7));
    assert_decoded(&converted(PlayerTextures::default(), &bc7));
}
