use super::selected_records::{prepass_pixels, prepass_renderer, prepass_scene};
use super::uniform_groups::{BLUE, GREEN, RED, YELLOW, group, pixels, registrations};
use super::*;
use crate::draw::{DeclaredFrame, DeclaredFrameSource, DeclaredFrameView};
use crate::object::InstanceGroup;
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Selected(Arc<Mutex<DeclaredFrame>>);
struct CountedSource(DeclaredFrame, Arc<AtomicUsize>);

impl DeclaredFrameSource for CountedSource {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(self.0.clone())
    }
}

impl DeclaredFrameSource for Selected {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        Ok(self.0.lock().clone())
    }
}

fn selected_renderer(context: &GpuContext, source: Arc<Selected>) -> ShadowedScene {
    let mut renderer = shadowed(
        context,
        &super::declared_casters::declared_scene_without_declared_placements(),
        settings(),
    )
    .unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations())
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    renderer
}

fn at_sides(left: [f32; 4], right: [f32; 4]) -> Vec<InstanceGroup> {
    vec![group(1, 0, -0.45, left), group(2, 0, 0.45, right)]
}

fn assert_sides(image: &[[u8; 4]], width: usize, left: [u8; 4], right: [u8; 4]) {
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(index, pixel)| { index % width < width / 2 && *pixel == left }),
        "left group must keep its own block: {left:?}"
    );
    assert!(
        image
            .iter()
            .enumerate()
            .any(|(index, pixel)| { index % width >= width / 2 && *pixel == right }),
        "right group must keep its own block: {right:?}"
    );
}

fn depth_route_pixels(
    context: &GpuContext,
    source: Arc<dyn DeclaredFrameSource>,
    shared_depth: bool,
) -> Vec<[u8; 4]> {
    let scene = prepass_scene();
    let mut renderer = prepass_renderer(context, &scene, &registrations());
    let mut route = route().with_group_source(source);
    if shared_depth {
        route = route.with_frame_depth();
    }
    renderer.scene_mut().set_deferred_route(Some(route));
    prepass_pixels(context, &scene, &mut renderer)
}

#[test]
fn selected_uniform_group_draws_on_first_frame_with_shared_and_independent_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let independent_source = Arc::new(CountedSource(
        DeclaredFrame {
            groups: at_sides([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]),
            constants: Vec::new(),
        },
        Arc::new(AtomicUsize::new(0)),
    ));
    let independent = depth_route_pixels(&context, independent_source.clone(), false);
    assert_eq!(independent_source.1.load(Ordering::SeqCst), 1);
    let shared_source = Arc::new(CountedSource(
        DeclaredFrame {
            groups: at_sides([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]),
            constants: Vec::new(),
        },
        Arc::new(AtomicUsize::new(0)),
    ));
    let shared = depth_route_pixels(&context, shared_source.clone(), true);
    assert_eq!(shared_source.1.load(Ordering::SeqCst), 1);
    let width = view().viewport().width as usize;
    assert_sides(&independent, width, RED, GREEN);
    assert_sides(&shared, width, RED, GREEN);
    assert_eq!(
        shared, independent,
        "both depth routes draw the same group pixels"
    );
}

#[test]
fn selected_groups_reorder_and_empty_selection_changes_drawn_pixels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Selected(Arc::new(Mutex::new(DeclaredFrame {
        groups: at_sides([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]),
        constants: Vec::new(),
    }))));
    let mut renderer = selected_renderer(&context, source.clone());
    let first = pixels(&mut renderer, &context);
    assert_sides(&first, view().viewport().width as usize, RED, GREEN);
    *source.0.lock() = DeclaredFrame {
        groups: vec![
            group(2, 0, -0.45, [0.0, 0.0, 1.0, 1.0]),
            group(1, 0, 0.45, [1.0, 1.0, 0.0, 1.0]),
        ],
        constants: Vec::new(),
    };
    let reordered = pixels(&mut renderer, &context);
    assert_sides(&reordered, view().viewport().width as usize, BLUE, YELLOW);
    *source.0.lock() = DeclaredFrame {
        groups: Vec::new(),
        constants: Vec::new(),
    };
    assert!(
        pixels(&mut renderer, &context)
            .iter()
            .all(|pixel| *pixel == [0; 4])
    );
}

#[test]
fn selected_group_refusal_preserves_active_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Selected(Arc::new(Mutex::new(DeclaredFrame {
        groups: vec![group(71, 0, 0.0, [0.2, 0.6, 0.8, 1.0])],
        constants: Vec::new(),
    }))));
    let mut renderer = selected_renderer(&context, source.clone());
    assert!(pixels(&mut renderer, &context).contains(&[51, 153, 204, 255]));
    let active = renderer.scene_mut().selected_declared_frame().unwrap();
    *source.0.lock() = DeclaredFrame {
        groups: vec![group(72, 9, 0.0, [0.0, 0.0, 0.0, 1.0])],
        constants: Vec::new(),
    };
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &target)
        .expect_err("an unregistered choice is refused");
    assert!(error.to_string().contains("group 72"), "{error}");
    assert!(Arc::ptr_eq(
        &active,
        &renderer.scene_mut().selected_declared_frame().unwrap()
    ));
    *source.0.lock() = DeclaredFrame {
        groups: vec![group(71, 0, 0.0, [0.2, 0.6, 0.8, 1.0])],
        constants: Vec::new(),
    };
    assert!(pixels(&mut renderer, &context).contains(&[51, 153, 204, 255]));
}
