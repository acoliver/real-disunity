//! A single texture replacement refreshes the declared import through the batch API.
use super::*;
use crate::draw::PreparedReplacements;
use worldrunner_render_plan::SceneReplacements;

#[test]
fn rendered_declared_import_tracks_replaced_resident_texture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = declared_scene();
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&register_texture_program(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let first = read_rgba8(&context, &albedo);
    assert_drawn_colour(&first, [182, 182, 182, 255]);

    let replacement = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![31, 197, 83, 255].into(),
    };
    let prepared = PreparedReplacements::new(
        &source,
        &SceneReplacements {
            textures: vec![(TextureHandle::from_raw(0), replacement)],
            meshes: Vec::new(),
        },
    )
    .unwrap();
    let (scene, pipelines) = renderer.scene_and_pipelines_mut();
    scene
        .replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
        .unwrap();
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let second = read_rgba8(&context, &albedo);
    assert_drawn_colour(&second, [31, 197, 83, 255]);
}
