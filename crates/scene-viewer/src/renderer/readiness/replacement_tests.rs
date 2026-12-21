//! A scene replacement counts, beside its scene, the renderer generation built while the live
//! one still holds its storage.
use super::replacement_beside;
use worldrunner_render_scene::compositor::RendererConfiguration;

#[test]
fn a_replacement_counts_the_generation_it_builds() {
    let limits = wgpu::Limits::default();
    let settings = RendererConfiguration::new(
        [1920, 1080],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let generation = settings.allocations().validate(&limits).unwrap();
    assert!(
        generation >= 1920 * 1080 * 4,
        "the frame targets are counted"
    );
    assert_eq!(replacement_beside(&settings, &limits), generation);
}
