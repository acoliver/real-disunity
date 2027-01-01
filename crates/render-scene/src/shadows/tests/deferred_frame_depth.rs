//! Shared frame-depth routes borrow the frame prepass depth.
use super::declared_casters::declared_scene;
use super::*;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeatureDeclaration, FrameError, PassDeclaration,
};
mod acceptance;
mod census_accounting;
mod combined;
mod groups;
mod lighting;
mod normals;
mod prefix;
mod prefix_capture;
mod prefix_stock;
mod refusals;
mod seven_passes;

#[test]
fn frame_depth_route_does_not_declare_a_private_depth_target() {
    let colors = vec![("frame-depth albedo", wgpu::TextureFormat::Rgba8Unorm)];
    let routes = [
        crate::draw::DeferredRoute::new(colors.clone())
            .with_depth_target("frame-depth private depth")
            .with_frame_depth(),
        crate::draw::DeferredRoute::new(colors.clone())
            .with_frame_depth()
            .with_depth_target("frame-depth private depth"),
        crate::draw::DeferredRoute::new(colors.clone()).with_frame_depth(),
    ];
    for route in routes {
        assert_eq!(route.declarations(), colors);
        let (_, handle) = route.shared_slot();
        assert_eq!(handle.targets(), colors.as_slice());
    }
}

#[test]
fn frame_depth_named_depth_conflicts_in_both_builder_orders() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    for route in [
        crate::draw::DeferredRoute::new(vec![(
            "frame-depth albedo",
            wgpu::TextureFormat::Rgba8Unorm,
        )])
        .with_depth_target("private depth")
        .with_frame_depth(),
        crate::draw::DeferredRoute::new(vec![(
            "frame-depth albedo",
            wgpu::TextureFormat::Rgba8Unorm,
        )])
        .with_frame_depth()
        .with_depth_target("private depth"),
    ] {
        renderer.scene_mut().set_deferred_route(Some(route));
        assert_eq!(
            renderer.scene_mut().check_route_options(),
            Err(FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: "with_frame_depth and with_depth_target are mutually exclusive".into(),
            })
        );
    }
}

#[test]
fn frame_depth_refuses_missing_prepass_even_when_opaque_is_present() {
    refuse_shared_plan(
        &[opaque_pass(true, true)],
        FrameError::MissingPass(PassEntry::new(PassSlot::DepthNormalPrepass)),
    );
}

#[test]
fn frame_depth_refuses_missing_depth() {
    let mut prepass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    prepass.color = Some(attachment("normals", wgpu::TextureFormat::Rgba16Float));
    refuse_shared_plan(
        &[prepass],
        FrameError::AttachmentContract(PassEntry::new(PassSlot::DepthNormalPrepass)),
    );
}

#[test]
fn frame_depth_refuses_missing_view() {
    refuse_shared_plan(
        &[shared_prepass()],
        FrameError::AttachmentView(ResourceRef::new("scene depth")),
    );
}

#[test]
fn frame_depth_refuses_d24_plus() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth24Plus,
        wgpu::TextureFormat::Depth24Plus,
        [8, 8],
        [8, 8],
        1,
        1,
    ));
}

#[test]
fn frame_depth_refuses_wrong_extent() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Depth32Float,
        [7, 8],
        [7, 8],
        1,
        1,
    ));
}

#[test]
fn frame_depth_refuses_four_samples() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Depth32Float,
        [8, 8],
        [8, 8],
        4,
        4,
    ));
}

#[test]
fn frame_depth_refuses_declared_format_that_differs_from_texture() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Depth24Plus,
        [8, 8],
        [8, 8],
        1,
        1,
    ));
}

#[test]
fn frame_depth_refuses_declared_sample_count_that_differs_from_texture() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Depth32Float,
        [8, 8],
        [8, 8],
        1,
        4,
    ));
}

#[test]
fn frame_depth_refuses_declared_size_that_differs_from_texture() {
    refuse_shared_texture(&RefusalSpec::new(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Depth32Float,
        [8, 8],
        [7, 8],
        1,
        1,
    ));
}

struct RefusalSpec {
    actual_format: wgpu::TextureFormat,
    declared_format: wgpu::TextureFormat,
    actual_size: [u32; 2],
    declared_size: [u32; 2],
    actual_samples: u32,
    declared_samples: u32,
}

impl RefusalSpec {
    fn new(
        actual_format: wgpu::TextureFormat,
        declared_format: wgpu::TextureFormat,
        actual_size: [u32; 2],
        declared_size: [u32; 2],
        actual_samples: u32,
        declared_samples: u32,
    ) -> Self {
        Self {
            actual_format,
            declared_format,
            actual_size,
            declared_size,
            actual_samples,
            declared_samples,
        }
    }

    fn expected(&self) -> FrameError {
        let entry = PassEntry::new(PassSlot::DepthNormalPrepass);
        if self.actual_format == wgpu::TextureFormat::Depth24Plus {
            FrameError::AttachmentView(ResourceRef::new("scene depth"))
        } else {
            FrameError::AttachmentContract(entry)
        }
    }
}

fn refuse_shared_texture(spec: &RefusalSpec) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let texture = context.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("frame-depth test"),
        size: wgpu::Extent3d {
            width: spec.actual_size[0],
            height: spec.actual_size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: spec.actual_samples,
        dimension: wgpu::TextureDimension::D2,
        format: spec.actual_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let resource = ResourceRef::new("scene depth");
    let view = AttachmentView::new(resource, &texture).unwrap();
    let mut pass = shared_prepass();
    let depth = pass.depth.as_mut().unwrap();
    depth.format = spec.declared_format;
    depth.size = spec.declared_size;
    depth.samples = spec.declared_samples;
    refuse_shared_plan_inner(&context, &[pass], &[view], spec.expected());
}

fn refuse_shared_plan(frame: &[PassDeclaration], expected: FrameError) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    refuse_shared_plan_inner(&context, frame, &[], expected);
}

fn refuse_shared_plan_inner(
    context: &GpuContext,
    frame: &[PassDeclaration],
    initial_views: &[AttachmentView],
    expected: FrameError,
) {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(
        crate::draw::DeferredRoute::new(vec![("albedo", wgpu::TextureFormat::Rgba8Unorm)])
            .with_frame_depth(),
    ));
    let mut passes = frame.to_vec();
    let before = passes.clone();
    let mut views = initial_views.to_vec();
    let mut declaration = FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    let declaration_before = declaration.clone();
    let depth = initial_views
        .iter()
        .find(|view| view.resource() == ResourceRef::new("scene depth"))
        .cloned()
        .or_else(|| {
            passes
                .iter()
                .any(|pass| pass.slot == PassSlot::DepthNormalPrepass)
                .then(|| frame_depth_source(context))
        });
    let frame = crate::draw::deferred::GbufferFrame {
        size: [8, 8],
        depth,
    };
    let result = renderer.scene_mut().plan_route(
        context.device(),
        &frame,
        &mut passes,
        &mut views,
        &mut declaration,
    );
    assert_eq!(result, Err(expected));
    assert_eq!(passes, before);
    assert_eq!(views.len(), initial_views.len());
    for (actual, before) in views.iter().zip(initial_views) {
        assert_eq!(actual.resource(), before.resource());
        assert_eq!(actual.texture(), before.texture());
    }
    assert_eq!(declaration, declaration_before);
    assert!(renderer.scene_mut().route_texture("albedo").is_none());
}

fn frame_depth_source(context: &GpuContext) -> AttachmentView {
    frame_depth_source_at(context, [8, 8])
}

fn frame_depth_source_at(context: &GpuContext, size: [u32; 2]) -> AttachmentView {
    let texture = context.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("frame-depth source"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    AttachmentView::new(ResourceRef::new("scene depth"), &texture).unwrap()
}

fn shared_prepass() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    pass.depth = Some(attachment("scene depth", wgpu::TextureFormat::Depth32Float));
    pass
}

fn attachment(name: &'static str, format: wgpu::TextureFormat) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource: ResourceRef::new(name),
        format,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn opaque_pass(color: bool, depth: bool) -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = color.then(|| attachment("scene color", wgpu::TextureFormat::Rgba8Unorm));
    pass.depth = depth.then(|| attachment("scene depth", wgpu::TextureFormat::Depth32Float));
    pass
}

#[test]
fn frame_depth_shared_plan_loads_the_prepass_and_allocates_only_colors() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = frame_depth_source(&context);
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(
        crate::draw::DeferredRoute::new(vec![("albedo", wgpu::TextureFormat::Rgba8Unorm)])
            .with_frame_depth(),
    ));
    let mut passes = vec![shared_prepass()];
    let mut views = vec![source.clone()];
    let mut declaration = FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    let result = renderer.scene_mut().plan_route(
        context.device(),
        &crate::draw::deferred::GbufferFrame {
            size: [8, 8],
            depth: Some(source.clone()),
        },
        &mut passes,
        &mut views,
        &mut declaration,
    );
    assert!(
        result.is_ok(),
        "unlit shared whole-frame planning must succeed"
    );
    let gbuffer = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::DeferredGbuffer)
        .unwrap();
    assert_eq!(
        gbuffer.depth.as_ref().unwrap().resource,
        source.resource(),
        "shared G-buffer must use frame prepass depth"
    );
    assert_eq!(
        gbuffer.depth.as_ref().unwrap().load,
        AttachmentLoad::Load,
        "shared G-buffer must preserve prepass depth"
    );
    assert_eq!(
        renderer.scene_mut().gbuffer_textures().len(),
        1,
        "shared route must allocate only its color target"
    );
    assert_eq!(
        views
            .iter()
            .filter(|view| view.resource() == source.resource())
            .count(),
        1
    );
}
