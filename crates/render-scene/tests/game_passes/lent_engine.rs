//! A game's passes sample the engine's constants and the installed water normal map, which the
//! renderer lends as imports.
use super::fixture::{Rig, SIZE, quad_scene, quad_scene_with};
use super::lent::{ClearKept, KEPT, Scenario, WATER_NORMAL, inventory, near, output};
use super::lighting::ssao;
use super::shadowed::effects_with;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::{
    RenderScene, SceneAppend, SceneSpecularConvention, SceneTexture, SceneWaterSettings,
    TexelFormat, TextureColorSpace, TextureHandle,
};
use worldrunner_render_scene::{
    compositor::{BRDF_TABLE_SAMPLES, BRDF_TABLE_SIZE, FrameInputError, FrameWaterNormalError},
    sky::preparation::{EnvironmentPreparation, encode},
    wgpu,
};

/// The half-float texels of the table the stock environment preparation integrates, with the
/// settings the engine's table uses.
fn stock_table(rig: &Rig) -> Vec<[f32; 4]> {
    let device = rig.context.device();
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stock source cube"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let cube = source.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    });
    let mut encoder = rig.context.submission().begin(device).unwrap();
    let maps = encode(
        device,
        rig.context.submission().census(),
        &mut encoder,
        &cube,
        EnvironmentPreparation {
            convention: SceneSpecularConvention::default(),
            cube_size: 1,
            source_lod_tail: 1,
            mip_count: 1,
            specular_intensity_micro: 1_000_000,
            lut_size: BRDF_TABLE_SIZE,
            samples: BRDF_TABLE_SAMPLES,
        },
        AllocationBudget(1 << 20),
    )
    .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let (_, table) = maps.views().unwrap();
    rig.read_half(table.texture())
}

#[test]
fn a_game_pass_samples_the_engine_constants_and_the_triangle_covers_the_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let (game_passes, _) = inventory(Scenario::Constants);
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = game_passes;
    });
    rig.render().unwrap();
    let image = output(&rig);
    assert!(
        image.iter().all(|texel| texel[3] == 255),
        "the full-screen triangle covers every pixel"
    );
    let band = |index: usize| Rig::pixel(&image, index * 16 + 8, 24);
    assert_eq!(band(0), [255, 255, 255, 255], "white");
    assert_eq!(band(1), [0, 0, 0, 255], "black");
    assert!(
        near(band(2), [128, 128, 255, 255], 1),
        "flat normal: {:?}",
        band(2)
    );

    let table = KEPT
        .with_borrow(|kept| kept.brdf.clone())
        .expect("the table was lent");
    let lent = rig.read_half(&table);
    let stock = stock_table(&rig);
    assert_eq!(
        lent, stock,
        "the lent table reads back equal to the stock one"
    );
    let size = BRDF_TABLE_SIZE as usize;
    let expected = stock[20 * size + 33];
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a value in 0..=255"
    )]
    let coded = |value: f32| (value * 255.0).round() as u8;
    let found = band(3);
    assert!(
        near(found, [coded(expected[0]), coded(expected[1]), 0, 255], 1),
        "the pass reads texel (33, 20) of the table: {found:?} against {expected:?}"
    );
    assert!(
        stock.iter().any(|texel| texel[0] > 0.0 && texel[1] > 0.0),
        "the table holds split-sum coefficients"
    );
}

#[test]
fn the_zero_placeholders_are_one_texel_textures_a_game_pass_samples() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let (game_passes, _) = inventory(Scenario::Zeros);
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = game_passes;
    });
    let census = rig.context.submission().census().clone();
    let before = census.snapshot().get(ResourceClass::Texture);
    rig.render().unwrap();
    rig.render().unwrap();
    let image = output(&rig);
    for (band, green) in [(0, 64), (1, 128), (2, 191), (3, 255)] {
        let found = Rig::pixel(&image, band * 16 + 8, 24);
        assert!(
            near(found, [128, green, 0, 255], 1),
            "band {band} reads a zero texel: {found:?}"
        );
    }
    KEPT.with_borrow(|kept| {
        let [first, second] = kept.zeros.as_slice() else {
            panic!("two frames lent the placeholders: {}", kept.zeros.len());
        };
        assert_eq!(first, second, "the placeholders are made once and shared");
        let found: Vec<_> = first
            .iter()
            .map(|texture| (texture.format(), texture.dimension(), texture.size()))
            .collect();
        let one = |depth| wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: depth,
        };
        assert_eq!(
            found,
            [
                (
                    wgpu::TextureFormat::R16Float,
                    wgpu::TextureDimension::D2,
                    one(1)
                ),
                (
                    wgpu::TextureFormat::R8Unorm,
                    wgpu::TextureDimension::D2,
                    one(1)
                ),
                (
                    wgpu::TextureFormat::Rg8Unorm,
                    wgpu::TextureDimension::D2,
                    one(1)
                ),
                (
                    wgpu::TextureFormat::Rg8Unorm,
                    wgpu::TextureDimension::D3,
                    one(1)
                ),
            ]
        );
    });
    let resident = census.snapshot().get(ResourceClass::Texture) - before;
    assert!(
        resident >= 2 + 1 + 2 + 2,
        "the four placeholders are counted in the census: {resident}"
    );
}

fn water_body() -> worldrunner_render_plan::SceneWaterBody {
    worldrunner_render_plan::SceneWaterBody {
        material: SceneWaterSettings::STOCK,
        surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: 0,
        east_min_millimeters: -10000,
        north_min_millimeters: -10000,
        east_extent_millimeters: 20000,
        north_extent_millimeters: 20000,
        color_micro: [50000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50000],
        roughness_micro: 200_000,
    }
}

/// The quad scene with a flat normal map as texture 1 and, when `bodies` is not empty, water
/// whose first body samples it.
fn water_scene(bodies: &[bool]) -> (RenderScene, Vec<worldrunner_render_plan::SceneWaterBody>) {
    let mut scene = quad_scene();
    scene
        .append_resources(SceneAppend {
            textures: vec![SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space: TextureColorSpace::Linear,
                width: 1,
                height: 1,
                mips: 1,
                bytes: vec![128, 128, 255, 255].into(),
            }],
            ..SceneAppend::default()
        })
        .unwrap();
    let bodies: Vec<_> = bodies
        .iter()
        .map(|mapped| {
            let mut body = water_body();
            body.material.normal = mapped.then(|| TextureHandle::from_raw(WATER_NORMAL));
            body
        })
        .collect();
    let effects = effects_with(Some(ssao()))
        .with_water_bodies(bodies.clone())
        .unwrap();
    let scene = scene
        .with_objects_and_effects(scene.geometry().objects().to_vec(), Some(effects))
        .unwrap();
    (scene, bodies)
}

fn frame_of_water(bodies: &[bool]) -> Vec<Result<bool, FrameWaterNormalError>> {
    let (scene, installed) = water_scene(bodies);
    let (game_passes, seen) = inventory(Scenario::Water);
    let mut rig = Rig::with_ssao(&scene, SIZE, ssao(), |settings| {
        settings.game_passes = game_passes;
        settings.water = installed;
    });
    let mut encoder = rig
        .context
        .submission()
        .begin(rig.context.device())
        .unwrap();
    rig.encode(&mut encoder).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    KEPT.with_borrow(|kept| {
        assert_eq!(
            kept.textures.as_ref().unwrap().current().unwrap_err(),
            FrameInputError::OutsideFrame
        );
    });
    std::mem::take(&mut seen.lock().unwrap().water)
}

#[test]
fn the_installed_water_normal_map_is_lent_when_water_is_installed_and_refused_otherwise() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    assert_eq!(
        frame_of_water(&[true, false]),
        [
            Ok(true),
            Err(FrameWaterNormalError::NoNormalMap { body: 1 }),
            Err(FrameWaterNormalError::UnknownBody { body: 2, bodies: 2 }),
        ],
        "the first body's map is the resident texture; the second has none"
    );
    assert_eq!(
        frame_of_water(&[]),
        [Err(FrameWaterNormalError::NoWater); 3],
        "a renderer without water lends no map"
    );
}

/// A `1x1` linear `Rgba8Unorm` texel scene with `normal` as texture 1 and, optionally, a second
/// texel as texture 0's replacement slot. The quad's own albedo (handle 0) is linear RG data,
/// so the stock water accepts a body mapping either handle.
fn texel_scene(bytes: Vec<u8>, extra: Option<Vec<u8>>) -> RenderScene {
    let mut scene = quad_scene_with(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![128, 128, 255, 255].into(),
    });
    let mut textures = vec![SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: bytes.into(),
    }];
    if let Some(extra) = extra {
        textures.push(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: extra.into(),
        });
    }
    scene
        .append_resources(SceneAppend {
            textures,
            ..SceneAppend::default()
        })
        .unwrap();
    scene
}

/// The scene with stock effects carrying `bodies`, for a rig whose game pass reads the lent table.
fn effects_scene(
    scene: &RenderScene,
    bodies: Vec<worldrunner_render_plan::SceneWaterBody>,
) -> RenderScene {
    let effects = effects_with(Some(ssao()))
        .with_water_bodies(bodies)
        .unwrap();
    scene
        .with_objects_and_effects(scene.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

fn run_frame(rig: &mut Rig) {
    let device = rig.context.device().clone();
    let mut encoder = rig.context.submission().begin(&device).unwrap();
    rig.encode(&mut encoder).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
}

fn water_rig(
    scene: &RenderScene,
    bodies: Vec<worldrunner_render_plan::SceneWaterBody>,
) -> (Rig, super::lent::Shared) {
    let (game_passes, seen) = inventory(Scenario::Water);
    let rig = Rig::with_ssao(scene, SIZE, ssao(), |settings| {
        settings.game_passes = game_passes;
        settings.water = bodies;
    });
    (rig, seen)
}

fn take_water(seen: &super::lent::Shared) -> Vec<Result<bool, FrameWaterNormalError>> {
    std::mem::take(&mut seen.lock().unwrap().water)
}

fn take_view(seen: &super::lent::Shared) -> Result<wgpu::TextureView, FrameWaterNormalError> {
    std::mem::take(&mut seen.lock().unwrap().water_normal_views)
        .into_iter()
        .next()
        .unwrap()
}

fn lent_body(normal: Option<u32>) -> worldrunner_render_plan::SceneWaterBody {
    let mut body = water_body();
    body.material.normal = normal.map(TextureHandle::from_raw);
    body
}

#[test]
fn normal_rebinds_on_replacement() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let (scene, installed) = water_scene(&[true]);
    let (mut rig, seen) = water_rig(&scene, installed.clone());
    run_frame(&mut rig);
    assert_eq!(
        take_water(&seen),
        vec![
            Ok(true),
            Err(FrameWaterNormalError::UnknownBody { body: 1, bodies: 1 }),
            Err(FrameWaterNormalError::UnknownBody { body: 2, bodies: 1 }),
        ],
        "the first body samples the resident texture"
    );
    let first_view = take_view(&seen).unwrap();
    // Replacement is refused while the scene's own water effects hold views of the texture
    // table, so the swap runs against a plain-effects scene with the same resident texture;
    // the cache checks run on the live rig's views instead.
    let plain = effects_scene(&texel_scene(vec![128, 128, 255, 255], None), Vec::new());
    let replacement = worldrunner_render_scene::draw::PreparedTextureReplacement::new(
        &plain,
        TextureHandle::from_raw(WATER_NORMAL),
        &SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![200, 200, 100, 255].into(),
        },
    )
    .unwrap();
    rig.gpu
        .replace_texture_prepared(
            &rig.context.device().clone(),
            rig.context.submission(),
            &rig.pipelines,
            &replacement,
        )
        .unwrap();
    run_frame(&mut rig);
    assert_eq!(
        take_water(&seen),
        vec![
            Ok(true),
            Err(FrameWaterNormalError::UnknownBody { body: 1, bodies: 1 }),
            Err(FrameWaterNormalError::UnknownBody { body: 2, bodies: 1 }),
        ],
        "the replacement at the same handle is lent after the swap"
    );
    let second_view = take_view(&seen).unwrap();
    assert_ne!(
        first_view, second_view,
        "the replacement invalidates the cached view"
    );

    // Body 0's installed handle moves to texture 0 (the quad albedo) while the scene's own
    // water effects still map handle 1, so the stock water validates and the game pass sees
    // the changed handle on the same texture table.
    let moved_scene = effects_scene(
        &texel_scene(vec![128, 128, 255, 255], Some(vec![200, 200, 100, 255])),
        vec![lent_body(Some(0))],
    );
    let (mut moved_rig, moved_seen) = water_rig(&moved_scene, vec![lent_body(Some(0))]);
    run_frame(&mut moved_rig);
    assert_eq!(
        take_water(&moved_seen),
        vec![
            Ok(false),
            Err(FrameWaterNormalError::UnknownBody { body: 1, bodies: 1 }),
            Err(FrameWaterNormalError::UnknownBody { body: 2, bodies: 1 }),
        ],
        "a changed handle on the same table binds the other texture"
    );
    let third_view = take_view(&moved_seen).unwrap();
    assert_ne!(
        first_view, third_view,
        "a changed handle rebinds the cached view"
    );

    let unmapped = effects_scene(&scene, vec![lent_body(None)]);
    let (mut unmapped_rig, unmapped_seen) = water_rig(&unmapped, vec![lent_body(None)]);
    run_frame(&mut unmapped_rig);
    assert_eq!(
        take_water(&unmapped_seen),
        vec![
            Err(FrameWaterNormalError::NoNormalMap { body: 0 }),
            Err(FrameWaterNormalError::UnknownBody { body: 1, bodies: 1 }),
            Err(FrameWaterNormalError::UnknownBody { body: 2, bodies: 1 }),
        ],
        "a missing map returns the typed error"
    );
    assert_eq!(
        std::mem::take(&mut unmapped_seen.lock().unwrap().water_normal_views),
        [Err(FrameWaterNormalError::NoNormalMap { body: 0 })],
        "the cache returns the typed error for a missing map"
    );
}
