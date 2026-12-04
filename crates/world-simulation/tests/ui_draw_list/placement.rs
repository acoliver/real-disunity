use super::*;

const RECT: UiRect = UiRect {
    origin: Vec2::new(10., 20.),
    size: Vec2::new(30., 10.),
};

fn affine(scale: f32, x: f32, y: f32) -> UiPlacement {
    UiPlacement::Affine {
        scale: Vec2::splat(scale),
        offset: Vec2::new(x, y),
    }
}
fn affine_axes(scale: Vec2, x: f32, y: f32) -> UiPlacement {
    UiPlacement::Affine {
        scale,
        offset: Vec2::new(x, y),
    }
}
fn solid(l: &mut UiDrawList<'_>, rect: UiRect) {
    l.solid_rect(rect, [1.; 4]).unwrap();
}
fn assert_bounds(draw: &UiDraw, expected: [f32; 4]) {
    for (got, want) in bounds(draw).into_iter().zip(expected) {
        assert!(
            (got - want).abs() < 1e-4,
            "{:?} != {expected:?}",
            bounds(draw)
        );
    }
}
fn limited(depth: usize, max_vertices: usize) -> UiDrawLimits {
    UiDrawLimits {
        max_stack_depth: depth,
        max_vertices,
        ..UiDrawLimits::default()
    }
}

#[test]
fn translate_moves_corners_and_pop_restores_identity() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(affine(1., 5., 7.)).unwrap();
    solid(&mut l, RECT);
    l.pop_modifier().unwrap();
    solid(&mut l, RECT);
    let p = l.finish().unwrap();
    assert_bounds(&p.draws[0], [15., 27., 30., 10.]);
    assert_bounds(&p.draws[1], [10., 20., 30., 10.]);
}

#[test]
fn scale_is_about_the_window_local_origin() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(affine(2., 3., 4.)).unwrap();
    solid(&mut l, RECT);
    let p = l.finish();
    assert_eq!(p, Err(UiError::UnbalancedStack));
    let mut l = list(&fonts);
    l.push_placement(affine(2., 3., 4.)).unwrap();
    solid(&mut l, RECT);
    l.pop_modifier().unwrap();
    assert_bounds(&l.finish().unwrap().draws[0], [23., 44., 60., 20.]);
}

#[test]
fn nested_affines_compose_as_scale_product_and_inner_offset_scaled_by_outer() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(affine(2., 10., 20.)).unwrap();
    l.push_placement(affine(3., 1., 2.)).unwrap();
    solid(&mut l, UiRect::new(1., 1., 2., 2.));
    l.pop_modifier().unwrap();
    solid(&mut l, UiRect::new(1., 1., 2., 2.));
    l.pop_modifier().unwrap();
    let p = l.finish().unwrap();
    // scale 6, offset (10 + 2 * 1, 20 + 2 * 2).
    assert_bounds(&p.draws[0], [18., 30., 12., 12.]);
    assert_bounds(&p.draws[1], [12., 22., 4., 4.]);
}

#[test]
fn non_uniform_placements_compose_each_axis_independently() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(affine_axes(Vec2::new(2., 0.5), 10., 20.))
        .unwrap();
    l.push_placement(affine_axes(Vec2::new(3., 4.), 1., 2.))
        .unwrap();
    solid(&mut l, UiRect::new(1., 1., 2., 2.));
    l.pop_modifier().unwrap();
    l.pop_modifier().unwrap();
    let p = l.finish().unwrap();
    assert_bounds(&p.draws[0], [18., 23., 12., 4.]);
}

#[test]
fn non_uniform_placement_scales_quad_and_clip_per_axis() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(affine_axes(Vec2::new(2., 0.5), 10., 10.))
        .unwrap();
    l.push_clip(UiRect::new(0., 0., 20., 20.)).unwrap();
    solid(&mut l, UiRect::new(2., 2., 10., 8.));
    l.pop_clip().unwrap();
    l.pop_modifier().unwrap();
    let p = l.finish().unwrap();
    assert_bounds(&p.draws[0], [14., 11., 20., 4.]);
    assert_eq!(p.draws[0].clip_rect, [10, 60, 40, 10]);
}

#[test]
fn hidden_drops_every_draw_kind_without_counting_it_and_pop_shows_siblings() {
    let (fonts, run) = text::fixture();
    let mut l = UiDrawList::new(
        UVec2::new(100, 80),
        &fonts,
        UiOrder {
            first_hierarchy: 5,
            ..UiOrder::default()
        },
        limited(8, 6),
    )
    .unwrap();
    l.push_placement(UiPlacement::Hidden).unwrap();
    // A nested affine stays hidden, but is still validated.
    assert_eq!(
        l.push_placement(affine(0., 0., 0.)),
        Err(UiError::InvalidRect)
    );
    l.push_placement(affine(2., 1., 1.)).unwrap();
    let rect = UiRect::new(0., 0., 20., 20.);
    solid(&mut l, rect);
    l.border_rect(
        rect,
        UiBorder {
            width: Vec2::ONE,
            color: [1.; 4],
            fill: Some([1.; 4]),
        },
    )
    .unwrap();
    l.image(images::image(), rect, UiImageOptions::default())
        .unwrap();
    l.nine_slice(images::image(), rect, UiNineSlice::default())
        .unwrap();
    l.text(
        &run,
        UiTextPlacement::new(rect),
        UiTextEffect::Shadow {
            color: [0., 0., 0., 1.],
            offset: Vec2::ONE,
        },
    )
    .unwrap();
    assert_eq!(l.draw_range(), 5..5);
    l.pop_modifier().unwrap();
    l.pop_modifier().unwrap();
    solid(&mut l, rect);
    assert_eq!(l.draw_range(), 5..6);
    let p = l.finish().unwrap();
    assert_eq!(p.draws.len(), 1);
    assert_eq!(p.draws[0].hierarchy_order, 5);
    assert_bounds(&p.draws[0], [0., 0., 20., 20.]);
    assert!(p.coverage.is_empty());
}

#[test]
fn placement_and_color_modifiers_apply_together_and_pop_restores_each() {
    let fonts = fonts();
    let mut l = list(&fonts);
    let tint = UiColorModifier {
        color: [0.5; 4],
        alpha: 0.5,
    };
    l.push_modifier(tint).unwrap();
    l.push_placement(affine(2., 4., 6.)).unwrap();
    solid(&mut l, RECT);
    l.push_modifier(tint).unwrap();
    solid(&mut l, RECT);
    l.pop_modifier().unwrap();
    l.pop_modifier().unwrap();
    solid(&mut l, RECT);
    l.pop_modifier().unwrap();
    solid(&mut l, RECT);
    let p = l.finish().unwrap();
    let colors: Vec<_> = p.draws.iter().map(|d| d.color).collect();
    let bits = |c: [f32; 4]| c.map(f32::to_bits);
    assert_eq!(bits(colors[0]), bits([0.5, 0.5, 0.5, 0.25]));
    assert_eq!(bits(colors[1]), bits([0.25, 0.25, 0.25, 0.0625]));
    assert_eq!(bits(colors[2]), bits([0.5, 0.5, 0.5, 0.25]));
    assert_eq!(bits(colors[3]), bits([1.; 4]));
    // The inner colour modifier inherits the placement; popping it keeps the placement.
    assert_bounds(&p.draws[0], [24., 46., 60., 20.]);
    assert_bounds(&p.draws[1], [24., 46., 60., 20.]);
    assert_bounds(&p.draws[2], [10., 20., 30., 10.]);
    assert_bounds(&p.draws[3], [10., 20., 30., 10.]);
}

#[test]
fn placement_inherits_colour_set_by_the_current_entry() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.set_color([0.5, 1., 1., 1.]).unwrap();
    l.set_alpha(0.5).unwrap();
    l.push_placement(affine(1., 1., 1.)).unwrap();
    solid(&mut l, RECT);
    l.pop_modifier().unwrap();
    let p = l.finish().unwrap();
    assert_eq!(
        p.draws[0].color.map(f32::to_bits),
        [0.5, 1., 1., 0.5].map(f32::to_bits)
    );
}

#[test]
fn clips_pushed_under_a_placement_are_placed_and_persist_after_the_pop() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_clip(UiRect::new(0., 0., 30., 30.)).unwrap();
    l.push_placement(affine(2., 10., 10.)).unwrap();
    l.push_clip(UiRect::new(0., 0., 20., 10.)).unwrap();
    solid(&mut l, UiRect::new(0., 0., 100., 80.));
    l.pop_clip().unwrap();
    l.push_clip_replace(UiRect::new(0., 0., 20., 10.)).unwrap();
    solid(&mut l, UiRect::new(0., 0., 100., 80.));
    l.pop_modifier().unwrap();
    solid(&mut l, UiRect::new(0., 0., 100., 80.));
    l.pop_clip().unwrap();
    l.pop_clip().unwrap();
    let p = l.finish().unwrap();
    // Placed rect is (10, 10, 40, 20) in viewport pixels, flipped to scissor space.
    assert_eq!(
        p.draws.iter().map(|d| d.clip_rect).collect::<Vec<_>>(),
        [[10, 50, 20, 20], [10, 50, 40, 20], [10, 50, 40, 20]]
    );
}

#[test]
fn hidden_clips_are_empty_and_stay_balanced() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(UiPlacement::Hidden).unwrap();
    l.push_clip(UiRect::new(0., 0., 20., 10.)).unwrap();
    l.push_clip_replace(UiRect::new(0., 0., 20., 10.)).unwrap();
    l.pop_clip().unwrap();
    l.pop_clip().unwrap();
    l.pop_modifier().unwrap();
    assert!(l.finish().unwrap().draws.is_empty());
}

#[test]
fn invalid_scale_and_offset_are_rejected_without_touching_the_stack() {
    let fonts = fonts();
    let mut l = list(&fonts);
    for scale in [
        Vec2::new(1., 0.),
        Vec2::new(-1., 1.),
        Vec2::new(f32::NAN, 1.),
        Vec2::new(1., f32::INFINITY),
    ] {
        assert_eq!(
            l.push_placement(affine_axes(scale, 0., 0.)),
            Err(UiError::InvalidRect)
        );
    }
    for (x, y) in [(f32::NAN, 0.), (0., f32::INFINITY), (f32::NEG_INFINITY, 0.)] {
        assert_eq!(
            l.push_placement(affine(1., x, y)),
            Err(UiError::InvalidRect)
        );
    }
    assert_eq!(l.pop_modifier(), Err(UiError::StackUnderflow));
    // A composition that overflows is refused too.
    l.push_placement(affine(1e30, 0., 0.)).unwrap();
    assert_eq!(
        l.push_placement(affine(1e30, 0., 0.)),
        Err(UiError::InvalidRect)
    );
    l.pop_modifier().unwrap();
    // A clip whose placed rectangle overflows is refused.
    l.push_placement(affine(1e30, 0., 0.)).unwrap();
    assert_eq!(
        l.push_clip(UiRect::new(0., 0., 1e30, 1.)),
        Err(UiError::InvalidRect)
    );
    l.pop_modifier().unwrap();
    assert!(l.finish().is_ok());
}

#[test]
fn placements_share_the_stack_depth_and_balance_with_modifiers() {
    let fonts = fonts();
    let mut l = UiDrawList::new(
        UVec2::new(100, 80),
        &fonts,
        UiOrder::default(),
        limited(3, 65_536),
    )
    .unwrap();
    l.push_placement(affine(1., 1., 1.)).unwrap();
    l.push_modifier(UiColorModifier::default()).unwrap();
    assert_eq!(
        l.push_placement(UiPlacement::Hidden),
        Err(UiError::StackLimit)
    );
    assert_eq!(
        l.push_modifier(UiColorModifier::default()),
        Err(UiError::StackLimit)
    );
    assert_eq!(l.finish(), Err(UiError::UnbalancedStack));
    let mut l = UiDrawList::new(
        UVec2::new(100, 80),
        &fonts,
        UiOrder::default(),
        limited(1, 65_536),
    )
    .unwrap();
    assert_eq!(
        l.push_placement(UiPlacement::Hidden),
        Err(UiError::StackLimit)
    );
    assert!(l.finish().is_ok());
}

#[test]
fn unpopped_placement_makes_finish_unbalanced() {
    let fonts = fonts();
    let mut l = list(&fonts);
    l.push_placement(UiPlacement::Hidden).unwrap();
    assert_eq!(l.finish(), Err(UiError::UnbalancedStack));
}

#[test]
fn text_translates_and_scales_but_refuses_effects_under_a_scale() {
    let (fonts, run) = text::fixture();
    let destination = UiRect::new(4., 6., 30., 20.);
    let draw_text =
        |l: &mut UiDrawList<'_>, effect| l.text(&run, UiTextPlacement::new(destination), effect);
    let mut l = list(&fonts);
    draw_text(&mut l, UiTextEffect::None).unwrap();
    l.push_placement(affine(1., 5., 7.)).unwrap();
    draw_text(&mut l, UiTextEffect::None).unwrap();
    // Without a scale change effects still work.
    draw_text(
        &mut l,
        UiTextEffect::Outline {
            color: [0., 0., 0., 1.],
            size: 1.,
        },
    )
    .unwrap();
    l.pop_modifier().unwrap();
    l.push_placement(affine(2., 0., 0.)).unwrap();
    draw_text(&mut l, UiTextEffect::None).unwrap();
    for effect in [
        UiTextEffect::Outline {
            color: [0., 0., 0., 1.],
            size: 1.,
        },
        UiTextEffect::Glow {
            color: [0., 0., 0., 1.],
            size: 1.,
        },
        UiTextEffect::Shadow {
            color: [0., 0., 0., 1.],
            offset: Vec2::ONE,
        },
    ] {
        assert_eq!(draw_text(&mut l, effect), Err(UiError::PlacementTextEffect));
    }
    l.pop_modifier().unwrap();
    l.push_placement(affine_axes(Vec2::new(1., 0.5), 0., 0.))
        .unwrap();
    assert_eq!(
        draw_text(
            &mut l,
            UiTextEffect::Outline {
                color: [0., 0., 0., 1.],
                size: 1.,
            }
        ),
        Err(UiError::PlacementTextEffect)
    );
    l.pop_modifier().unwrap();
    let p = l.finish().unwrap();
    // Four passes of the same glyph run: plain, translated, translated with an
    // outline, and scaled.
    let each = p.draws.len() / 4;
    assert!(each > 0 && p.draws.len() == each * 4);
    let pass = |n: usize| &p.draws[n * each..(n + 1) * each];
    for i in 0..each {
        let base = bounds(&pass(0)[i]);
        let moved = [base[0] + 5., base[1] + 7., base[2], base[3]];
        assert_bounds(&pass(1)[i], moved);
        // The outline pass pads each glyph quad around the same centre.
        let padded = bounds(&pass(2)[i]);
        let growth = [padded[2] - base[2], padded[3] - base[3]];
        assert!(growth[0] > 0. && growth[1] > 0.);
        assert_bounds(
            &pass(2)[i],
            [
                moved[0] - growth[0] / 2.,
                moved[1] - growth[1] / 2.,
                padded[2],
                padded[3],
            ],
        );
        assert_bounds(&pass(3)[i], base.map(|v| v * 2.));
    }
}
