use super::*;
use crate::player_textures::FIRST_PLAYER_TEXTURE;
use worldrunner_render_plan::{
    SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
};
use worldrunner_render_scene::simulation::UiTarget;
use worldrunner_world_simulation::graphics::MaterialId;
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
        SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        },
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
        texture: Some(UiTexture::Image(1 << 40)),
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
        SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        },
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

#[test]
fn a_render_texture_draw_with_a_game_material_is_left_out_before_its_offer() {
    let material = game_material();
    let target = RenderTextureId::from_bits((1 << 32) | 4);
    let shaped = UiDraw {
        material: Some(material),
        texture: Some(UiTexture::Target(target)),
        ..draw(7, 2, [0, 0, 64, 64])
    };
    let mut plan = UiPresentation {
        draws: vec![draw(-3, 1, [0, 0, 64, 64]), shaped],
        shaders: BTreeMap::from([(material, "Game/Silhouette".to_owned())]),
        ..Default::default()
    };
    let sampler = TextureSampler {
        filter: TextureFilter::Point,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    };
    let offers = vec![(
        target,
        UiOffer::Written(UiTarget::new(target, None, sampler).unwrap()),
    )];
    let mut lines = Vec::new();
    let shown = PlayerUi::default().offer_targets(&mut plan, offers, |line| lines.push(line));
    assert_eq!(plan.draws.len(), 1);
    assert!(shown.is_empty(), "a left-out draw binds no texture");
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("Game/Silhouette") && lines[0].contains("is left out"));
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
