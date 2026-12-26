//! Invalid shared frame-depth routes are refused before route state or declarations mutate.
use super::super::deferred_lighting::lit_route;
use super::*;
use worldrunner_render_post::ResourceRef;

#[test]
fn frame_depth_lit_route_refuses_missing_opaque_depth_view_without_mutation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = frame_depth_source(&context);
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(lit_route().with_frame_depth()));
    let mut passes = vec![shared_prepass(), opaque_pass(true, true)];
    passes[1]
        .depth
        .as_mut()
        .expect("opaque depth declaration")
        .resource = ResourceRef::new("missing opaque depth");
    let before_passes = passes.clone();
    let mut views = vec![source.clone()];
    let before_views = views.clone();
    let mut declaration = FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    let before_declaration = declaration.clone();
    let result = renderer.scene_mut().plan_route(
        context.device(),
        &crate::draw::deferred::GbufferFrame {
            size: [8, 8],
            depth: Some(source),
        },
        &mut passes,
        &mut views,
        &mut declaration,
    );
    assert_eq!(
        result,
        Err(FrameError::AttachmentView(ResourceRef::new(
            "missing opaque depth"
        ))),
        "missing writable depth view must refuse planning"
    );
    assert_eq!(passes, before_passes);
    assert_eq!(views.len(), before_views.len());
    for (actual, before) in views.iter().zip(&before_views) {
        assert_eq!(actual.resource(), before.resource());
        assert_eq!(actual.texture(), before.texture());
        assert_eq!(actual.format(), before.format());
        assert_eq!(actual.size(), before.size());
    }
    assert_eq!(declaration, before_declaration);
    assert!(renderer.scene_mut().gbuffer_textures().is_empty());
}
