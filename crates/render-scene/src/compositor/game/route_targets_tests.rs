//! A game pass that writes a target under a deferred route target's name: the frame must
//! hold one texture for the name, and route lighting must read what the game pass wrote.
use super::targets::RouteViews;
use super::{
    ColorOutput, GamePassSpec, GameTargets, TargetDeclaration, TargetExtent, TargetStore,
    reconcile_loads,
};
use crate::device::GpuContext;
use parking_lot::RwLock;
use std::sync::Arc;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, FeatureDeclaration, FeaturePass,
    FrameState, GameFeatureId, GamePassId, PassDeclaration, PassSlot, PlanningViews, ResourceRef,
    validate_frame,
};

const FEATURE: GameFeatureId = GameFeatureId::new("route_targets");
const ROUTE_WRITER: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "route-writer",
    index: 0,
};

const NAME: &str = "route albedo";
const SIZE: [u32; 2] = [8, 8];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn route_texture(context: &GpuContext, size: [u32; 2]) -> wgpu::Texture {
    context
        .submission()
        .census()
        .create_texture(
            context.device(),
            NAME,
            worldrunner_render_gpu::census::ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some(NAME),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )
        .unwrap()
        .resource()
}

fn route_pass() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::DeferredGbuffer);
    pass.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new(NAME),
        format: FORMAT,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

fn opaque_pass() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene color"),
        format: FORMAT,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass.depth = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene depth"),
        format: wgpu::TextureFormat::Depth32Float,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

fn lighting_pass() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::DeferredLighting);
    pass.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene color"),
        format: FORMAT,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

#[test]
fn game_pass_writing_a_route_target_renders_and_lights_its_value() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let texture = route_texture(&context, SIZE);
    let view = AttachmentView::new(ResourceRef::new(NAME), &texture).unwrap();
    let borrowed = view.clone();
    let route_view = RouteViews::new(move |name: &str| (name == NAME).then(|| borrowed.clone()));
    let store = Arc::new(TargetStore::build_with_route(
        context.device(),
        None,
        &[TargetDeclaration::new(
            NAME,
            FORMAT,
            TargetExtent::Fixed(SIZE),
        )],
        SIZE,
        &[NAME],
        Some(&route_view),
    ));
    let targets = GameTargets::new(store);
    let mut passes = vec![route_pass(), opaque_pass()];
    let mut ordered = vec![view.clone()];
    let mut planning = PlanningViews::new(&mut ordered);
    let spec = GamePassSpec::new(ROUTE_WRITER)
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Target(ResourceRef::new(NAME))]);
    let game = targets
        .plan_pass(&spec, &mut passes, &mut planning)
        .unwrap();
    passes.retain(|pass| pass.slot != PassSlot::Opaque);
    passes.push(lighting_pass());
    reconcile_loads(&mut passes);
    let mut lighting = FeaturePass::new(PassSlot::DeferredLighting);
    lighting.reads = vec![ResourceRef::new(NAME)];
    lighting.color_format = Some(FORMAT);
    let mut route_feature = FeatureDeclaration::new(PassSlot::DeferredGbuffer);
    route_feature.passes[0].color_format = Some(FORMAT);
    let features = [
        route_feature,
        FeatureDeclaration {
            passes: vec![game],
            effects: Vec::new(),
        },
        FeatureDeclaration {
            passes: vec![lighting],
            effects: Vec::new(),
        },
    ];
    validate_frame(&passes, &features, &[]).unwrap();
    let game_pass = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Game(ROUTE_WRITER))
        .unwrap();
    assert_eq!(
        game_pass.color.as_ref().unwrap().load,
        AttachmentLoad::Load,
        "the game pass loads what the route cleared"
    );
    assert_eq!(
        ordered.len(),
        1,
        "the route view is the only view for the name"
    );
    assert_eq!(
        targets.texture(NAME).unwrap(),
        texture,
        "the game store resolves the name to the route texture"
    );
    assert_eq!(
        targets.route_texture(NAME).unwrap(),
        texture,
        "route_texture lends the route texture"
    );
    assert_eq!(
        targets.route_view(NAME).unwrap().texture(),
        &texture,
        "route_view lends the route view"
    );
}

#[test]
fn borrowed_route_view_tracks_the_scheduled_game_resource_version() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let texture = route_texture(&context, SIZE);
    let route_view = AttachmentView::new(ResourceRef::new(NAME), &texture).unwrap();
    let source = RouteViews::new(move |_| Some(route_view.clone()));
    let store = TargetStore::build_with_route(
        context.device(),
        None,
        &[TargetDeclaration::new(
            NAME,
            FORMAT,
            TargetExtent::Fixed(SIZE),
        )],
        SIZE,
        &[NAME],
        Some(&source),
    );
    let targets = GameTargets::new(Arc::new(store));
    let scheduled = ResourceRef {
        version: 4,
        ..ResourceRef::new(NAME)
    };
    let view = targets.view(scheduled).unwrap();
    assert_eq!(view.resource(), scheduled);
}

#[test]
fn route_target_with_extra_mips_is_rejected_before_schedule_use() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let texture = route_texture(&context, SIZE);
    let route_view = AttachmentView::new(ResourceRef::new(NAME), &texture).unwrap();
    let source = RouteViews::new(move |_| Some(route_view.clone()));
    let store = TargetStore::build_with_route(
        context.device(),
        None,
        &[TargetDeclaration::new(NAME, FORMAT, TargetExtent::Fixed(SIZE)).mips(2)],
        SIZE,
        &[NAME],
        Some(&source),
    );
    let targets = GameTargets::new(Arc::new(store));
    assert!(matches!(
        targets.view(ResourceRef {
            mip: 1,
            ..ResourceRef::new(NAME)
        }),
        Err(worldrunner_render_post::FrameError::AttachmentView(_))
    ));
}

#[test]
fn route_view_rejects_a_name_the_route_does_not_declare() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let texture = route_texture(&context, SIZE);
    let view = AttachmentView::new(ResourceRef::new(NAME), &texture).unwrap();
    let source = RouteViews::new(move |name| (name == NAME).then(|| view.clone()));
    let store = TargetStore::build_with_route(
        context.device(),
        None,
        &[TargetDeclaration::new(
            NAME,
            FORMAT,
            TargetExtent::Fixed(SIZE),
        )],
        SIZE,
        &[NAME],
        Some(&source),
    );
    let targets = GameTargets::new(Arc::new(store));
    assert!(matches!(
        targets.route_view("unknown route target"),
        Err(worldrunner_render_post::FrameError::AttachmentView(resource))
            if resource.name == "unknown route target"
    ));
}

#[test]
fn route_view_follows_the_route_texture_after_resize() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let initial_texture = route_texture(&context, SIZE);
    let resized = [SIZE[0] * 2, SIZE[1] * 2];
    let resized_texture = route_texture(&context, resized);
    let initial = AttachmentView::new(ResourceRef::new(NAME), &initial_texture).unwrap();
    let current = Arc::new(RwLock::new(initial));
    let source = {
        let current = current.clone();
        RouteViews::new(move |_| Some(current.read().clone()))
    };
    let store = TargetStore::build_with_route(
        context.device(),
        None,
        &[TargetDeclaration::new(
            NAME,
            FORMAT,
            TargetExtent::Fixed(SIZE),
        )],
        SIZE,
        &[NAME],
        Some(&source),
    );
    let targets = GameTargets::new(Arc::new(store));
    *current.write() = AttachmentView::new(ResourceRef::new(NAME), &resized_texture).unwrap();
    assert_eq!(
        targets.route_view(NAME).unwrap().texture(),
        &resized_texture
    );
}
