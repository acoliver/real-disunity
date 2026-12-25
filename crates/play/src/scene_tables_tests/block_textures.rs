//! A DXT5 player texture drawn by the viewer: block-compressed on a device that samples blocks.
use worldrunner_render_plan::simulation::SpriteTextures;
use worldrunner_scene_viewer::{ResourceClass, RetainedDriver, RetainedHost, RetainedTick};

use super::*;
use crate::player_textures::{FIRST_PLAYER_TEXTURE, PlayerTextures};
use worldrunner_disunity_runtime::{PlayerTexture, TextureDimension};
use worldrunner_scene_viewer::SharedGpu;

/// A driver that changes nothing between frames.
struct Still;

impl RetainedDriver for Still {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
}

const SIDE: u32 = 256;
const DXT5: u32 = 12;

fn dxt5_texture() -> PlayerTexture {
    PlayerTexture {
        format: DXT5,
        width: SIDE,
        height: SIDE,
        mips: 1,
        linear: false,
        generation: 1,
        distance_spread: 0,
        depth: 0,
        dimension: TextureDimension::D2,
        graphics_format: 0,
        bytes: vec![0; (SIDE as usize / 4).pow(2) * 16],
    }
}

fn window() -> PlayerWindow {
    PlayerWindow {
        title: "block textures".into(),
        size: [64, 64],
        fixed_dt: None,
        max_frames: None,
        capture_frames: BTreeSet::new(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    }
}

/// The texture bytes resident on the device after the viewer drew one frame of an object
/// textured with the DXT5 player texture `textures` converted.
fn resident_texture_bytes(mut textures: PlayerTextures) -> u64 {
    let mut sprites = SpriteTextures::default();
    textures.convert(FIRST_PLAYER_TEXTURE, &dxt5_texture(), None, &mut sprites);
    let content = Content {
        meshes: BTreeMap::from([(100, mesh(1000))]),
        textures: sprites
            .textures
            .into_iter()
            .map(|(identity, texture)| (identity, std::sync::Arc::unwrap_or_clone(texture)))
            .collect(),
    };
    let scene = SceneTables::initial_scene(None).unwrap();
    let mut viewer = RetainedHost::new(scene, viewer_options(&window())).unwrap();
    let mut view = object(1, 100, at(0., 0., 0.));
    let mut slots = view.slots.to_vec();
    slots[0].texture = FIRST_PLAYER_TEXTURE;
    view.slots = slots.into();
    let mut tables = SceneTables::new().unwrap();
    for edit in update(&mut tables, &[view], &content).into_updates() {
        viewer.apply(edit).unwrap();
    }
    let mut driver = Still;
    let mut run = viewer
        .windowless(&mut driver, Some(SharedGpu::headless_for_test()))
        .unwrap();
    assert!(run.frame_settled().unwrap());
    let bytes = run
        .host()
        .statistics()
        .unwrap()
        .resident_bytes
        .get(ResourceClass::Texture);
    run.shutdown().unwrap();
    bytes
}

#[test]
fn a_dxt5_player_texture_is_resident_as_blocks_on_a_device_that_samples_them() {
    let features = SharedGpu::headless_for_test().adapter().unwrap().features();
    if !features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
        eprintln!("skipped: the adapter has no block compression");
        return;
    }
    let blocks = resident_texture_bytes(PlayerTextures::for_features(features));
    let decoded = resident_texture_bytes(PlayerTextures::default());
    let saved = u64::from(SIDE * SIDE * 4) - u64::from(SIDE * SIDE);
    assert!(
        blocks + saved * 9 / 10 <= decoded,
        "blocks hold {blocks} bytes and decoded texels {decoded}; DXT5 is a quarter of RGBA8"
    );
}
