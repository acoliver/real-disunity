use super::*;

fn reserves(effects: Option<&worldrunner_render_plan::SceneEffects>) -> bool {
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let (settings, _) = setup::configuration(
        wgpu::Features::empty(),
        COLOR,
        size,
        crate::tests::CLAMP,
        effects,
    )
    .unwrap();
    settings.contour_ids
}

#[test]
fn initial_content_reserves_contour_ids_when_its_effects_define_styles() {
    let outlined = crate::renderer::retained_tests::contour_ids::contour_source();
    assert!(reserves(outlined.effects()));
    assert!(!reserves(crate::tests::scene(false).effects()));
    assert!(!reserves(None));
}
