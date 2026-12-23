use super::*;
use crate::offscreen::{AssetError, Assets};
use crate::player_textures::FIRST_PLAYER_TEXTURE;
use std::sync::Arc;
use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture};
use worldrunner_render_plan::{
    SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
};
use worldrunner_render_scene::simulation::UiTarget;
use worldrunner_world_simulation::graphics::MaterialId;
use worldrunner_world_simulation::presentation::CoverageTexture;
use worldrunner_world_simulation::ui::presentation::{UiDraw, UiMaterial};

fn draw(order: i32, hierarchy: usize, clip_rect: [u32; 4]) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        corner_colors: None,
        extra_uv: Default::default(),
        distance_field: None,
        triangle_uv: None,
        corners: [[8., 8., 0.], [24., 8., 0.], [24., 24., 0.], [8., 24., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        texture: None,
        material: None,
        sorting_layer: 2,
        sorting_order: order,
        hierarchy_order: hierarchy,
        pop_of: None,
        clip_rect,
    }
}

#[test]
fn exported_ui_replaces_retained_contributions_when_only_order_or_clip_changes() {
    let mut player = PlayerUi::default();
    let textures = SpriteTextures::default();
    let images = PlayerTextures::default();
    let mut plan = UiPresentation {
        draws: vec![draw(-3, 2, [0, 0, 64, 64]), draw(7, 1, [12, 12, 8, 8])],
        ..Default::default()
    };
    for revision in 0..3 {
        let update = player
            .update(
                plan.clone(),
                screen(64, 4096),
                &textures,
                &images,
                |message| panic!("{message}"),
            )
            .unwrap();
        assert!(matches!(update, Some(RetainedUpdate::Ui(_))));
        assert_eq!(player.plan.as_ref(), Some(&plan));
        assert_eq!(player.updates, revision + 1);
        assert!(
            player
                .update(
                    plan.clone(),
                    screen(64, 4096),
                    &textures,
                    &images,
                    |message| { panic!("{message}") }
                )
                .unwrap()
                .is_none()
        );
        if revision == 0 {
            plan.draws[1].sorting_order = 9;
            plan.draws[1].hierarchy_order = 3;
        } else {
            plan.draws[1].clip_rect = [14, 14, 4, 4];
        }
    }
}

fn game_material() -> UiMaterial {
    UiMaterial {
        id: MaterialId::from_bits((1 << 32) | 3),
        generation: 2,
    }
}

fn screen(side: u32, max_texture: u32) -> Screen {
    Screen {
        size: [side, side],
        max_texture,
    }
}

#[test]
fn fully_clipped_camera_draw_needs_no_image_even_in_a_visible_run() {
    use worldrunner_world_simulation::{ComponentHandle, ui::presentation::CanvasCamera};

    let material = game_material();
    let owner = Some(CanvasCamera {
        camera: ComponentHandle::from_identity_parts(1, 1, 1).unwrap(),
        layer: 8,
        world_per_pixel: 1.,
    });
    let visible = UiDraw {
        canvas_camera: owner,
        material: Some(material),
        ..draw(7, 1, [0, 0, 32, 32])
    };
    let mut clipped = material_draw(material, [40., 8., 16., 16.]);
    clipped.canvas_camera = owner;
    clipped.clip_rect = visible.clip_rect;
    let mut plan = UiPresentation {
        draws: vec![visible.clone(), clipped],
        shaders: BTreeMap::from([(material, "Game/Filters".to_owned())]),
        ..Default::default()
    };
    let mut ui = PlayerUi::default();
    ui.prepare(
        &mut plan,
        screen(64, 4096),
        &SpriteTextures::default(),
        &PlayerTextures::default(),
        |message| panic!("{message}"),
    )
    .expect("the clipped draw does not require a texture");
    assert_eq!(plan.draws, [visible]);
    assert!(ui.frame().is_some(), "the visible draw still has an atlas");
}

/// The updates of `plan` three frames in a row on a square screen of 64 pixels whose device
/// takes textures up to `max_texture` pixels a side.
fn update_three_times(
    plan: &UiPresentation,
    max_texture: u32,
) -> (PlayerUi, Vec<String>, Vec<RetainedUpdate>) {
    let mut player = PlayerUi::default();
    let mut textures = SpriteTextures::default();
    textures.textures.insert(
        FIRST_PLAYER_TEXTURE,
        Arc::new(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        }),
    );
    let images = PlayerTextures::default();
    let (mut lines, mut updates) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let viewport = screen(64, max_texture);
        let mut plan = plan.clone();
        player
            .prepare(&mut plan, viewport, &textures, &images, |line| {
                lines.push(line);
            })
            .unwrap();
        player.offer_targets(&mut plan, Vec::new(), |line| lines.push(line));
        let update = player.update(plan, viewport, &textures, &images, |line| lines.push(line));
        updates.extend(update.unwrap());
    }
    (player, lines, updates)
}

fn material_draw(material: UiMaterial, rect: [f32; 4]) -> UiDraw {
    let [x, y, width, height] = rect;
    UiDraw {
        material: Some(material),
        texture: Some(UiTexture::Image(FIRST_PLAYER_TEXTURE)),
        corners: [
            [x, y, 0.],
            [x + width, y, 0.],
            [x + width, y + height, 0.],
            [x, y + height, 0.],
        ],
        ..draw(7, 2, [0, 0, 64, 64])
    }
}

#[test]
fn game_material_scratch_uses_the_current_screen_on_prepare_and_resize() {
    let material = game_material();
    let mut plan = UiPresentation {
        draws: vec![UiDraw {
            material: Some(material),
            ..draw(7, 2, [0, 0, 64, 64])
        }],
        shaders: BTreeMap::from([(material, "Game/Filters".to_owned())]),
        ..Default::default()
    };
    let mut player = PlayerUi::default();
    let textures = SpriteTextures::default();
    let images = PlayerTextures::default();
    let initial = screen(64, 4096);
    player
        .prepare(&mut plan, initial, &textures, &images, |line| {
            panic!("{line}")
        })
        .unwrap();
    assert_scratch_size(&player, initial.size);

    let resized = screen(128, 4096);
    player
        .update(plan, resized, &textures, &images, |line| panic!("{line}"))
        .unwrap();
    assert_scratch_size(&player, resized.size);
}

fn assert_scratch_size(player: &PlayerUi, expected: [u32; 2]) {
    let frame = player.frame().expect("game material run");
    let [atlas, scratch] = crate::offscreen::UiFrame::render_texture_ids();
    assert_eq!(atlas, crate::offscreen::atlas_id());
    let scratch = frame.render_texture(scratch).unwrap();
    assert_eq!([scratch.width, scratch.height], expected);
}

#[test]
fn game_material_graphics_with_unavailable_images_are_left_out_and_named_once() {
    let material = game_material();
    let mut plan = UiPresentation {
        draws: vec![
            material_draw(material, [8., 8., 16., 16.]),
            material_draw(material, [30., 8., 16., 16.]),
            UiDraw {
                texture: Some(UiTexture::Image(FIRST_PLAYER_TEXTURE)),
                ..draw(9, 3, [0, 0, 64, 64])
            },
        ],
        shaders: BTreeMap::from([(material, "Game/Filters".to_owned())]),
        ..Default::default()
    };
    plan.draws[0].texture = Some(UiTexture::Image(FIRST_PLAYER_TEXTURE + 1));
    let mut textures = SpriteTextures::default();
    textures.textures.insert(
        FIRST_PLAYER_TEXTURE,
        Arc::new(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        }),
    );

    let mut player = PlayerUi::default();
    let images = PlayerTextures::default();
    let mut reports = Vec::new();
    for frame in 0..3 {
        let update = player
            .update(plan.clone(), screen(64, 4096), &textures, &images, |line| {
                reports.push(line);
            })
            .unwrap();
        assert_eq!(update.is_some(), frame == 0);
    }

    let retained = player.plan.as_ref().unwrap();
    assert_eq!(retained.draws.len(), 2);
    assert_eq!(
        retained.draws[0].texture,
        Some(UiTexture::Image(FIRST_PLAYER_TEXTURE))
    );
    assert_eq!(
        retained.draws[1].texture,
        Some(UiTexture::Image(FIRST_PLAYER_TEXTURE))
    );
    let layers = retained.layers([64, 64], 4096);
    assert_eq!(layers.runs.len(), 1);
    assert_eq!(layers.runs[0].spans.len(), 1);
    assert_eq!(layers.runs[0].spans[0].draws, 0..1);
    assert_eq!(
        reports,
        [format!(
            "UI image {} is left out: graphic has a game material; no texture was stored by the managed host",
            FIRST_PLAYER_TEXTURE + 1
        )]
    );
}

#[test]
fn game_material_graphics_keep_scene_images_the_program_reads_without_sprite_textures() {
    // A game shader reads its image through the program, which resolves scene textures and
    // stored textures that sprite conversion refused. Only an image the managed host never
    // stored is unreadable on every path.
    let material = game_material();
    let mut plan = UiPresentation {
        draws: vec![material_draw(material, [8., 8., 16., 16.])],
        shaders: BTreeMap::from([(material, "Game/Filters".to_owned())]),
        ..Default::default()
    };
    plan.draws[0].texture = Some(UiTexture::Image(FIRST_PLAYER_TEXTURE - 1));
    let mut player = PlayerUi::default();
    let (textures, images) = (SpriteTextures::default(), PlayerTextures::default());
    let mut reports = Vec::new();
    player
        .update(plan, screen(64, 4096), &textures, &images, |line| {
            reports.push(line);
        })
        .unwrap();

    assert_eq!(player.plan.as_ref().unwrap().draws.len(), 1);
    assert!(
        reports.iter().all(|line| !line.contains("is left out")),
        "{reports:?}"
    );
}

#[test]
fn a_draw_with_a_game_material_becomes_one_overlay_quad_and_the_work_that_draws_it() {
    let material = game_material();
    let plan = UiPresentation {
        draws: vec![
            draw(-3, 1, [0, 0, 64, 64]),
            material_draw(material, [8., 8., 16., 16.]),
            material_draw(material, [30., 8., 16., 16.]),
        ],
        shaders: BTreeMap::from([(material, "Game/Silhouette".to_owned())]),
        ..Default::default()
    };
    let (player, lines, updates) = update_three_times(&plan, 4096);
    assert!(lines.is_empty(), "{lines:?}");
    let [RetainedUpdate::Ui(overlay)] = updates.as_slice() else {
        panic!("one overlay for three identical frames");
    };
    assert_eq!(overlay.quad_count(), 2, "the default draw and one run");
    assert!(overlay.shows_layers());
    assert!(player.frame().is_some(), "the run is drawn every frame");
    assert_eq!(
        player.game_material_draws(),
        &BTreeMap::from([("Game/Silhouette".to_owned(), 2)])
    );
}

/// Three runs of 40 pixels square, apart by default draws, over a screen of 64 pixels square.
fn three_runs() -> UiPresentation {
    let material = game_material();
    UiPresentation {
        draws: vec![
            material_draw(material, [0., 0., 40., 40.]),
            draw(-3, 1, [0, 0, 64, 64]),
            material_draw(material, [0., 0., 40., 40.]),
            draw(-3, 1, [0, 0, 64, 64]),
            material_draw(material, [0., 0., 40., 40.]),
        ],
        shaders: BTreeMap::from([(material, "Game/Silhouette".to_owned())]),
        ..Default::default()
    }
}

#[test]
fn runs_that_do_not_fit_one_screen_of_atlas_are_all_drawn_by_a_larger_atlas() {
    let (player, lines, updates) = update_three_times(&three_runs(), 4096);
    assert!(lines.is_empty(), "{lines:?}");
    let [RetainedUpdate::Ui(overlay)] = updates.as_slice() else {
        panic!("one overlay");
    };
    assert_eq!(overlay.quad_count(), 5, "two default draws and three runs");
    assert!(player.frame().is_some());
}

#[test]
fn a_run_that_does_not_fit_the_atlas_at_the_device_limit_is_left_out_and_named_once() {
    let (player, lines, updates) = update_three_times(&three_runs(), 64);
    assert_eq!(
        lines,
        [
            "UI material 4294967299 (shader Game/Silhouette) is left out: its run of 40x40 pixels does not fit the layer atlas, which grows to at most 64 pixels a side"
        ],
        "one line for one material across three frames"
    );
    let [RetainedUpdate::Ui(overlay)] = updates.as_slice() else {
        panic!("one overlay");
    };
    assert_eq!(
        overlay.quad_count(),
        3,
        "two default draws and the one run that fits"
    );
    assert!(player.frame().is_some());
}

#[test]
fn a_default_draw_is_unchanged() {
    let plan = UiPresentation {
        draws: vec![draw(-3, 1, [0, 0, 64, 64]), draw(7, 2, [4, 4, 8, 8])],
        ..Default::default()
    };
    let (player, lines, _) = update_three_times(&plan, 4096);
    assert_eq!(player.plan.as_ref(), Some(&plan));
    assert!(player.frame().is_none());
    assert!(lines.is_empty());
    assert!(player.game_material_draws().is_empty());
}

/// The render texture the draw of [`over_target`] reads.
fn read_target() -> RenderTextureId {
    RenderTextureId::from_bits((1 << 32) | 4)
}

/// A default draw, and a draw with a game material that reads [`read_target`].
fn over_target() -> UiPresentation {
    let material = game_material();
    let shaped = UiDraw {
        material: Some(material),
        texture: Some(UiTexture::Target(read_target())),
        ..draw(7, 2, [0, 0, 64, 64])
    };
    UiPresentation {
        draws: vec![draw(-3, 1, [0, 0, 64, 64]), shaped],
        shaders: BTreeMap::from([(material, "Game/Silhouette".to_owned())]),
        ..Default::default()
    }
}

/// What the host offers of [`read_target`] while no frame made a device texture for it.
fn bare_target() -> UiTarget {
    let sampler = TextureSampler {
        filter: TextureFilter::Point,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    };
    UiTarget::new(read_target(), None, sampler).unwrap()
}

#[test]
fn a_render_texture_draw_with_a_game_material_keeps_both_draws_over_a_written_offer() {
    let mut plan = over_target();
    let offers = vec![(read_target(), UiOffer::Written(bare_target()))];
    let mut lines = Vec::new();
    let shown = PlayerUi::default().offer_targets(&mut plan, offers, |line| lines.push(line));
    assert_eq!(plan.draws.len(), 2, "{lines:?}");
    assert_eq!(
        shown.iter().map(UiTarget::id).collect::<Vec<_>>(),
        [read_target()]
    );
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn a_render_texture_draw_with_a_game_material_over_an_unavailable_offer_is_left_out_and_named_once()
{
    let mut ui = PlayerUi::default();
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut plan = over_target();
        let offers = vec![(read_target(), UiOffer::Unavailable("destroyed"))];
        let shown = ui.offer_targets(&mut plan, offers, |line| lines.push(line));
        assert_eq!(plan.draws, over_target().draws[..1]);
        assert!(shown.is_empty(), "a left-out draw binds no texture");
    }
    assert_eq!(
        lines,
        [format!(
            "UI render texture {:?} is left out: destroyed",
            read_target()
        )]
    );
}

#[test]
fn a_render_texture_draw_with_a_game_material_over_an_unwritten_offer_stays_and_is_named_once() {
    let mut ui = PlayerUi::default();
    let mut lines = Vec::new();
    for _ in 0..2 {
        let mut plan = over_target();
        let offers = vec![(read_target(), UiOffer::Unwritten(bare_target()))];
        let shown = ui.offer_targets(&mut plan, offers, |line| lines.push(line));
        assert_eq!(plan.draws.len(), 2, "{lines:?}");
        assert_eq!(
            shown.iter().map(UiTarget::id).collect::<Vec<_>>(),
            [read_target()]
        );
    }
    assert_eq!(
        lines,
        [format!(
            "UI render texture {:?} shows nothing until a frame draws it",
            read_target()
        )]
    );
}

/// A default draw, and a draw without a material that reads [`read_target`].
fn over_target_without_material() -> UiPresentation {
    let sampling = UiDraw {
        texture: Some(UiTexture::Target(read_target())),
        ..draw(7, 2, [0, 0, 64, 64])
    };
    UiPresentation {
        draws: vec![draw(-3, 1, [0, 0, 64, 64]), sampling],
        ..Default::default()
    }
}

/// One frame of `plan`: the preparation, then `offer` for [`read_target`], which answers whether
/// or not a prepared draw reads it. Returns the number of prepared draws and the offered textures.
fn player_frame(
    ui: &mut PlayerUi,
    mut plan: UiPresentation,
    offer: UiOffer,
    lines: &mut Vec<String>,
) -> (usize, Vec<RenderTextureId>) {
    ui.prepare(
        &mut plan,
        screen(64, 4096),
        &SpriteTextures::default(),
        &PlayerTextures::default(),
        |line| lines.push(line),
    )
    .unwrap();
    let prepared = plan.draws.len();
    let offers = vec![(read_target(), offer)];
    let shown = ui.offer_targets(&mut plan, offers, |line| lines.push(line));
    (prepared, shown.iter().map(UiTarget::id).collect())
}

/// Four frames of `plan`, whose second draw reads an unavailable texture.
fn assert_left_out_on_every_frame(plan: &UiPresentation) {
    let mut ui = PlayerUi::default();
    let mut lines = Vec::new();
    let frames: Vec<_> = (0..4)
        .map(|_| {
            let offer = UiOffer::Unavailable("destroyed");
            let (prepared, shown) = player_frame(&mut ui, plan.clone(), offer, &mut lines);
            assert!(shown.is_empty(), "a left-out draw binds no texture");
            (prepared, ui.frames)
        })
        .collect();
    assert_eq!(
        frames,
        [(2, 1), (1, 2), (1, 2), (1, 2)],
        "(prepared draws, UI frames built) by frame"
    );
    assert_eq!(
        lines,
        [format!(
            "UI render texture {:?} is left out: destroyed",
            read_target()
        )]
    );
}

#[test]
fn a_draw_over_an_unavailable_texture_stays_out_of_every_prepared_plan() {
    assert_left_out_on_every_frame(&over_target_without_material());
}

#[test]
fn a_material_draw_over_an_unavailable_texture_stays_out_of_every_prepared_plan() {
    assert_left_out_on_every_frame(&over_target());
}

#[test]
fn a_left_out_draw_is_prepared_again_once_the_host_offers_its_texture() {
    let mut ui = PlayerUi::default();
    let mut lines = Vec::new();
    let mut frame =
        |offer| player_frame(&mut ui, over_target_without_material(), offer, &mut lines);
    frame(UiOffer::Unavailable("destroyed"));
    assert_eq!(
        frame(UiOffer::Written(bare_target())),
        (1, Vec::new()),
        "no prepared draw reads the texture in the frame that first offers it"
    );
    assert_eq!(
        frame(UiOffer::Written(bare_target())),
        (2, vec![read_target()])
    );
}

#[test]
fn a_draw_that_returns_to_the_plan_is_prepared_before_its_texture_is_asked_about_again() {
    let mut ui = PlayerUi::default();
    let mut lines = Vec::new();
    let mut frame = |plan| {
        let offer = UiOffer::Unavailable("destroyed");
        player_frame(&mut ui, plan, offer, &mut lines).0
    };
    let mut without = over_target_without_material();
    without.draws.truncate(1);
    frame(over_target_without_material());
    frame(without);
    assert_eq!(frame(over_target_without_material()), 2);
}

#[test]
fn unchanged_material_runs_keep_prepared_draws_until_a_clip_edit() {
    let material = game_material();
    let mut plan = UiPresentation {
        draws: vec![UiDraw {
            material: Some(material),
            ..draw(7, 2, [0, 0, 64, 64])
        }],
        shaders: BTreeMap::from([(material, "Game/Filters".to_owned())]),
        ..Default::default()
    };
    let mut player = PlayerUi::default();
    let textures = SpriteTextures::default();
    let images = PlayerTextures::default();
    let screen = screen(64, 4096);
    let prepare = |player: &mut PlayerUi, plan: &UiPresentation| {
        player
            .prepare(&mut plan.clone(), screen, &textures, &images, |line| {
                panic!("{line}")
            })
            .unwrap();
        player.prepared.as_ref().unwrap().0.draws.as_ptr()
    };
    let before = prepare(&mut player, &plan);
    assert_eq!(before, prepare(&mut player, &plan));
    assert_scratch_size(&player, screen.size);
    plan.draws[0].clip_rect = [9, 9, 12, 12];
    prepare(&mut player, &plan);
    assert_eq!(
        player.prepared.as_ref().unwrap().0.draws[0].clip_rect,
        [9, 9, 12, 12]
    );
}

/// One default draw and one game-material quad, plus a coverage atlas keyed 3 the text draw
/// samples, for the reuse tests.
fn covered_plan() -> UiPresentation {
    let mut plan = UiPresentation {
        draws: vec![
            draw(-3, 1, [0, 0, 64, 64]),
            material_draw(game_material(), [8., 8., 16., 16.]),
        ],
        shaders: BTreeMap::from([(game_material(), "Game/Silhouette".to_owned())]),
        ..Default::default()
    };
    plan.draws[0].kind = UiDrawKind::Text;
    plan.draws[0].texture = Some(UiTexture::Coverage(3));
    plan.coverage.insert(3, coverage(255));
    plan
}

fn coverage(value: u8) -> CoverageTexture {
    CoverageTexture {
        width: 1,
        height: 1,
        bytes: [value].into(),
    }
}

/// The host answers nothing, so only the frame's own meshes can come back.
struct NoAssets;

impl Assets for NoAssets {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, _: u64, _: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok(None)
    }

    fn sampler(
        &self,
        _: u64,
    ) -> Result<Option<worldrunner_disunity_runtime::TextureSampler>, AssetError> {
        Ok(None)
    }
}

/// Sprite textures holding the one white image the material draws read, so `prepare` keeps them.
fn sprite_textures() -> SpriteTextures {
    let mut textures = SpriteTextures::default();
    textures.textures.insert(
        FIRST_PLAYER_TEXTURE,
        Arc::new(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        }),
    );
    textures
}

#[test]
fn a_signed_zero_extra_uv_change_rebuilds_the_cached_mesh_channel_and_generation() {
    let mut plan = covered_plan();
    plan.draws.remove(0);
    plan.coverage.clear();
    let mut ui = PlayerUi::default();
    let (textures, images) = (sprite_textures(), PlayerTextures::default());
    let viewport = screen(64, 4096);
    ui.prepare(&mut plan, viewport, &textures, &images, |line| {
        panic!("{line}")
    })
    .unwrap();
    let before = run_mesh(&ui);
    assert_eq!(
        uv1_bits(&before),
        [0; 16],
        "the quad sets none of the second set"
    );

    plan.draws[0].extra_uv[0].uv1[0] = -0.0;
    ui.prepare(&mut plan, viewport, &textures, &images, |line| {
        panic!("{line}")
    })
    .unwrap();
    let after = run_mesh(&ui);
    assert_eq!(
        uv1_bits(&after)[0],
        (-0.0_f32).to_bits(),
        "the -0.0 bit reached the cached channel 5"
    );
    assert_ne!(
        after.generation, before.generation,
        "the mesh generation changed"
    );
}

/// The floats of the mesh's channel 5 (the second texture-coordinate set), as bit patterns.
fn uv1_bits(mesh: &MeshChannels) -> Vec<u32> {
    mesh.channels
        .iter()
        .find(|channel| channel.number == 5)
        .expect("the mesh holds channel 5")
        .data
        .iter()
        .map(|value| value.to_bits())
        .collect()
}

/// The mesh of the frame's first run, as its assets answer for an unknown generation. `UiFrame`
/// numbers its run meshes from `1 << 62`.
fn run_mesh(ui: &PlayerUi) -> MeshChannels {
    frame_assets(ui)
        .mesh(1 << 62, 0)
        .unwrap()
        .expect("the run mesh")
}

/// The frame's assets with a host that stores nothing.
fn frame_assets(ui: &PlayerUi) -> crate::offscreen::UiAssets<'_> {
    ui.frame().expect("the plan has runs").assets(&NoAssets)
}

#[test]
fn a_coverage_only_change_refreshes_the_overlay_once_and_then_skips() {
    let mut plan = covered_plan();
    let mut ui = PlayerUi::default();
    let (textures, images) = (sprite_textures(), PlayerTextures::default());
    let viewport = screen(64, 4096);
    let update = |ui: &mut PlayerUi, plan: UiPresentation| {
        ui.update(plan, viewport, &textures, &images, |line| panic!("{line}"))
            .unwrap()
    };

    let Some(RetainedUpdate::Ui(first)) = update(&mut ui, plan.clone()) else {
        panic!("the first update builds the overlay");
    };
    assert!(first.quad_count() >= 2, "the text draw and the run");
    let mesh = run_mesh(&ui);
    let layers = ui.layers.clone();
    assert_eq!(
        ui.frames, 1,
        "the first update packs layers and builds the frame"
    );

    plan.coverage.insert(3, coverage(128));
    assert!(
        update(&mut ui, plan.clone()).is_some(),
        "the coverage refreshes"
    );
    assert!(update(&mut ui, plan).is_none(), "then the repeat skips");
    assert_eq!(ui.updates, 2, "one overlay for each coverage");
    assert_eq!(ui.frames, 1, "no layer was repacked and no frame rebuilt");
    assert_eq!(run_mesh(&ui), mesh, "the run mesh is the first one");
    assert_eq!(ui.layers, layers, "the layers are the first ones");
}

#[test]
fn an_overlay_rebuilt_for_an_order_change_shares_the_unchanged_coverage_texture() {
    let mut plan = covered_plan();
    let mut ui = PlayerUi::default();
    let (textures, images) = (sprite_textures(), PlayerTextures::default());
    let viewport = screen(64, 4096);
    let mut update = |plan: UiPresentation| {
        let Some(RetainedUpdate::Ui(overlay)) = ui
            .update(plan, viewport, &textures, &images, |line| panic!("{line}"))
            .unwrap()
        else {
            panic!("the plan changed, so the overlay is rebuilt");
        };
        overlay
    };
    let first = update(plan.clone());
    plan.draws[0].sorting_order += 1;
    let second = update(plan);
    let glyphs = |overlay: &UiOverlay| {
        overlay
            .textures_for_test()
            .find(|(key, _)| *key == UiTexture::Coverage(3))
            .map(|(_, texture)| std::ptr::from_ref::<SceneTexture>(texture))
            .expect("the text draw's coverage texture")
    };
    assert_eq!(glyphs(&first), glyphs(&second));
}
