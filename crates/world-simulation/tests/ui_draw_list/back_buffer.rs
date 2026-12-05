use super::*;
use worldrunner_world_simulation::ui::presentation::UiDrawKind;

fn style() -> UiBackBuffer {
    UiBackBuffer {
        source: UiRect::new(0., 0., 1., 1.),
        radius_px: 150.,
        tint: [180. / 255., 180. / 255., 180. / 255., 1.],
        scale: Vec2::ONE,
        insets: UiInsets::default(),
        desaturation: 0.,
        gamma: 1.0,
    }
}

#[test]
fn back_buffer_accepts_default_arguments_and_preserves_order() {
    let fonts = fonts();
    let mut l = list(&fonts);
    let dest = UiRect::new(1., 2., 10., 20.);
    l.solid_rect(dest, [1.; 4]).unwrap();
    l.back_buffer_rect(dest, None, style()).unwrap();
    l.solid_rect(dest, [1.; 4]).unwrap();
    let p = l.finish().unwrap();
    let draw = &p.draws[1];
    assert_eq!(
        bounds(draw).map(f32::to_bits),
        [1., 2., 10., 20.].map(f32::to_bits)
    );
    assert_eq!(draw.hierarchy_order, 6);
    assert_eq!(draw.color.map(f32::to_bits), style().tint.map(f32::to_bits));
    assert!(matches!(draw.kind, UiDrawKind::BackBuffer(_)));
    assert_eq!(draw.texture, None);
}

#[test]
fn back_buffer_rejects_empty_destination_and_source() {
    let fonts = fonts();
    let mut l = list(&fonts);
    let empty = UiRect::new(0., 0., 0., 1.);
    assert_eq!(
        l.back_buffer_rect(empty, None, style()),
        Err(UiError::InvalidRect)
    );
    assert_eq!(
        l.back_buffer_rect(
            style().source,
            None,
            UiBackBuffer {
                source: empty,
                ..style()
            }
        ),
        Err(UiError::InvalidRect)
    );
    assert!(l.draw_range().is_empty());
}

#[test]
fn back_buffer_rejects_radius_outside_scaled_range() {
    let fonts = fonts();
    let mut l = list(&fonts);
    for radius_px in [9., 301., f32::NAN] {
        assert_eq!(
            l.back_buffer_rect(
                style().source,
                None,
                UiBackBuffer {
                    radius_px,
                    ..style()
                }
            ),
            Err(UiError::InvalidBlurRadius)
        );
    }
    l.back_buffer_rect(
        style().source,
        None,
        UiBackBuffer {
            radius_px: 450.,
            scale: Vec2::splat(1.5),
            ..style()
        },
    )
    .unwrap();
}

#[test]
fn back_buffer_rejects_missing_mask_texture() {
    let fonts = fonts();
    let mut l = list(&fonts);
    let mask = UiImage {
        id: UiImageId(42),
        size: UVec2::ZERO,
    };
    assert_eq!(
        l.back_buffer_rect(style().source, Some(mask), style()),
        Err(UiError::InvalidImage)
    );
    assert!(l.draw_range().is_empty());
}
