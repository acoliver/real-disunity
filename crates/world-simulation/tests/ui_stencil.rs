#![cfg(feature = "ui")]
//! Stencil mask pops: a renderer's pop materials draw after its last descendant, with the
//! mask's own geometry and clip rectangle, and pop slots carry world materials.
use std::sync::Arc;

use worldrunner_world_simulation::graphics::{
    MaterialEdit, MaterialId, PropertyValue, ShaderSource, WorldShader,
};
use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, CanvasRenderer, FontBook, RectTransform, TextFieldStyle, TextRun,
    UiControl, UiExtraUv, UiGeometry, UiKey, UiLimits, UiRouter, UiTextField, UiVertex,
    contribution::{extract_ui, extract_ui_layout},
    presentation::{UiDrawKind, UiPresentation},
};
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ObjectHandle, ParentSpace, TextInput, World, WorldSettings,
};

fn game_material(world: &mut World, name: &str) -> MaterialId {
    let shader = world
        .create_shader(WorldShader {
            name: name.into(),
            source: Some(ShaderSource {
                file: format!("{name}.assets"),
                path_id: 1,
            }),
        })
        .unwrap();
    world.create_material(shader).unwrap()
}

fn vertex(x: f32, y: f32, u: f32, v: f32) -> UiVertex {
    UiVertex {
        position: [x, y, 0.],
        normal: [0.; 3],
        uv: [u, v],
        color: [1.; 4],
        extra_uv: UiExtraUv::default(),
    }
}

fn quad_geometry(size: f32) -> Arc<UiGeometry> {
    Arc::new(
        UiGeometry::new(
            vec![
                vertex(-size, -size, 0., 0.),
                vertex(-size, size, 0., 1.),
                vertex(size, size, 1., 1.),
                vertex(size, -size, 1., 0.),
            ],
            vec![0, 1, 2, 2, 3, 0],
        )
        .unwrap(),
    )
}

fn renderer(main: Option<MaterialId>, pop: Option<MaterialId>, size: f32) -> CanvasRenderer {
    CanvasRenderer {
        geometry: Some(quad_geometry(size)),
        material_count: u32::from(main.is_some()),
        pop_material_count: u32::from(pop.is_some()),
        world_material: main,
        pop_world_material: pop,
        ..CanvasRenderer::default()
    }
}

fn node(world: &mut World, parent: Option<ObjectHandle>) -> ObjectHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    if let Some(parent) = parent {
        world
            .set_parent(object, Some(parent), ParentSpace::KeepLocal)
            .unwrap();
    }
    object
}

fn canvas_root(world: &mut World) -> ObjectHandle {
    let root = node(world, None);
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Default::default()
            }),
        )
        .unwrap();
    root
}

fn mask_scene() -> (
    World,
    FontBook,
    MaterialId,
    MaterialId,
    MaterialId,
    MaterialId,
) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-mask-push");
    let child = game_material(&mut world, "ui-mask-child");
    let pop = game_material(&mut world, "ui-mask-pop");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    let mut mask_renderer = renderer(Some(push), Some(pop), 4.);
    mask_renderer.clip_rect = Some([-3., -3., 6., 6.]);
    world
        .add_component(mask, ComponentDesc::CanvasRenderer(mask_renderer))
        .unwrap();
    let child_node = node(&mut world, Some(mask));
    let mut child_renderer = renderer(Some(child), None, 6.);
    child_renderer.clip_rect = Some([-2., -2., 4., 4.]);
    world
        .add_component(child_node, ComponentDesc::CanvasRenderer(child_renderer))
        .unwrap();
    let sibling_material = game_material(&mut world, "ui-mask-sibling");
    let sibling = node(&mut world, Some(root));
    world
        .add_component(
            sibling,
            ComponentDesc::CanvasRenderer(renderer(Some(sibling_material), None, 4.)),
        )
        .unwrap();
    (
        world,
        FontBook::new(UiLimits::default()).unwrap(),
        push,
        child,
        pop,
        sibling_material,
    )
}

fn material_draws(plan: &UiPresentation) -> Vec<usize> {
    plan.draws
        .iter()
        .enumerate()
        .filter_map(|(index, draw)| draw.material.map(|_| index))
        .collect()
}

#[test]
fn pop_draw_comes_after_last_descendant_and_before_next_sibling() {
    let (world, fonts, push, child, pop, sibling) = mask_scene();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let presentation = UiPresentation::from_plan(&plan);
    let at = material_draws(&presentation);
    assert_eq!(
        at.len(),
        4,
        "push, child, pop, sibling: {:?}",
        presentation.draws
    );
    let ids: Vec<_> = at
        .iter()
        .map(|&index| presentation.draws[index].material.unwrap().id)
        .collect();
    assert_eq!(ids, vec![push, child, pop, sibling]);
    assert!(
        presentation.draws[at[2]].hierarchy_order < presentation.draws[at[3]].hierarchy_order,
        "pop stays before the sibling"
    );
}

#[test]
fn pop_draws_use_the_mask_geometry_and_clip() {
    let (world, fonts, _push, _child, _pop, _sibling) = mask_scene();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let presentation = UiPresentation::from_plan(&plan);
    let at = material_draws(&presentation);
    let [push, child, pop, _sibling] = at.as_slice() else {
        panic!("expected push, child, pop and sibling draws");
    };
    assert_eq!(
        presentation.draws[*pop].corners, presentation.draws[*push].corners,
        "pop reuses the mask geometry"
    );
    assert_eq!(
        presentation.draws[*pop].clip_rect, presentation.draws[*push].clip_rect,
        "pop keeps the mask clip rectangle"
    );
    assert_ne!(
        presentation.draws[*pop].corners, presentation.draws[*child].corners,
        "pop geometry is the mask's, not the child's"
    );
}

#[test]
fn pop_world_materials_are_stored_and_cleared_with_the_count() {
    let id = MaterialId::from_bits(9);
    let result = CanvasRenderer {
        material_count: 1,
        pop_material_count: 1,
        ..CanvasRenderer::default()
    }
    .with_material(true, 0, 7, Some(id));
    assert!(result.is_ok(), "pop slot zero accepts a world material");
    let renderer = result.unwrap();
    assert_eq!(renderer.pop_world_material, Some(id));
    let emptied = CanvasRenderer {
        pop_material_count: 0,
        ..renderer
    };
    assert_eq!(emptied.normalized().unwrap().pop_world_material, None);
    let slot_one = CanvasRenderer {
        material_count: 1,
        pop_material_count: 2,
        ..CanvasRenderer::default()
    };
    assert!(slot_one.with_material(true, 1, 8, Some(id)).is_err());
}

#[test]
fn unmasked_ui_draws_keep_their_material_and_geometry() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let material = game_material(&mut world, "ui-plain");
    let root = canvas_root(&mut world);
    let leaf = node(&mut world, Some(root));
    world
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(renderer(Some(material), None, 4.)),
        )
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let presentation = UiPresentation::from_plan(&plan);
    let draws: Vec<_> = presentation
        .draws
        .iter()
        .filter(|draw| draw.material.is_some())
        .collect();
    assert_eq!(draws.len(), 1, "one material draw, no pop");
    assert_eq!(draws[0].material.unwrap().id, material);
}

#[test]
fn a_mask_without_children_emits_push_then_pop() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-empty-mask-push");
    let pop = game_material(&mut world, "ui-empty-mask-pop");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    world
        .add_component(
            mask,
            ComponentDesc::CanvasRenderer(renderer(Some(push), Some(pop), 4.)),
        )
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let draws = UiPresentation::from_plan(&plan);
    let ids: Vec<_> = draws
        .draws
        .iter()
        .filter_map(|draw| draw.material.map(|material| material.id))
        .collect();
    assert_eq!(ids, [push, pop]);
}

/// An outer and an inner mask whose only leaf is the last descendant of both, with the
/// materials in the order their draws must take.
fn nested_mask_scene() -> (World, [MaterialId; 5]) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let outer_push = game_material(&mut world, "ui-outer-push");
    let inner_push = game_material(&mut world, "ui-inner-push");
    let child = game_material(&mut world, "ui-shared-child");
    let inner_pop = game_material(&mut world, "ui-inner-pop");
    let outer_pop = game_material(&mut world, "ui-outer-pop");
    let root = canvas_root(&mut world);
    let outer = node(&mut world, Some(root));
    world
        .add_component(
            outer,
            ComponentDesc::CanvasRenderer(renderer(Some(outer_push), Some(outer_pop), 4.)),
        )
        .unwrap();
    let inner = node(&mut world, Some(outer));
    world
        .add_component(
            inner,
            ComponentDesc::CanvasRenderer(renderer(Some(inner_push), Some(inner_pop), 3.)),
        )
        .unwrap();
    let last = node(&mut world, Some(inner));
    world
        .add_component(
            last,
            ComponentDesc::CanvasRenderer(renderer(Some(child), None, 2.)),
        )
        .unwrap();
    (world, [outer_push, inner_push, child, inner_pop, outer_pop])
}

#[test]
fn nested_masks_sharing_a_last_descendant_pop_inner_first() {
    let (world, expected) = nested_mask_scene();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = UiPresentation::from_plan(&extract_ui(&world, &fonts, [8, 8]).unwrap());
    let ids: Vec<_> = plan
        .draws
        .iter()
        .filter_map(|draw| draw.material.map(|material| material.id))
        .collect();
    assert_eq!(ids, expected);
}

#[test]
fn nested_mask_pops_are_ordered_in_the_plan_rows() {
    let (world, expected) = nested_mask_scene();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let ids: Vec<_> = plan
        .graphics
        .iter()
        .filter_map(|row| row.graphic.material.map(|material| material.id))
        .collect();
    assert_eq!(
        ids, expected,
        "plan rows before the presentation sorts them"
    );
}

#[test]
fn a_zero_alpha_mask_emits_neither_push_nor_pop() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-transparent-mask-push");
    let pop = game_material(&mut world, "ui-transparent-mask-pop");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    let mut transparent = renderer(Some(push), Some(pop), 4.);
    transparent.alpha = 0.;
    world
        .add_component(mask, ComponentDesc::CanvasRenderer(transparent))
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let draws = UiPresentation::from_plan(&plan);
    assert!(draws.draws.iter().all(|draw| draw.material.is_none()));
}

#[test]
fn a_mask_root_of_a_nested_canvas_still_orders_its_child_and_pop() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-nested-mask-push");
    let child = game_material(&mut world, "ui-nested-mask-child");
    let pop = game_material(&mut world, "ui-nested-mask-pop");
    let sibling_material = game_material(&mut world, "ui-nested-mask-sibling");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    world
        .add_component(
            mask,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Default::default()
            }),
        )
        .unwrap();
    world
        .add_component(
            mask,
            ComponentDesc::CanvasRenderer(renderer(Some(push), Some(pop), 4.)),
        )
        .unwrap();
    let nested = node(&mut world, Some(mask));
    let leaf = node(&mut world, Some(nested));
    world
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(renderer(Some(child), None, 6.)),
        )
        .unwrap();
    let sibling = node(&mut world, Some(root));
    world
        .add_component(
            sibling,
            ComponentDesc::CanvasRenderer(renderer(Some(sibling_material), None, 4.)),
        )
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let draws = UiPresentation::from_plan(&plan);
    let ids: Vec<_> = draws
        .draws
        .iter()
        .filter_map(|draw| draw.material.map(|material| material.id))
        .collect();
    assert_eq!(ids, [push, child, pop, sibling_material]);
}

/// A focused text field on `field` with "AB" typed and selected, so it draws both a
/// selection and a caret.
fn selected_text_field(world: &World, field: ObjectHandle) -> (UiRouter, FontBook) {
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(test_font::font()).unwrap();
    let mut router = UiRouter::default();
    router.controls.insert(field, UiControl::text_field());
    router.text_fields.insert(
        field,
        UiTextField::new(TextRun::new(font), 10, &fonts).unwrap(),
    );
    let layout = world.ui_layout([400, 300].into(), &router.layout).unwrap();
    router.key(world, &layout, UiKey::Tab, true, false).unwrap();
    router
        .text(world, &layout, &fonts, &TextInput::Commit("AB".into()))
        .unwrap();
    for key in [UiKey::Shift, UiKey::Home] {
        router.key(world, &layout, key, true, false).unwrap();
    }
    assert_eq!(router.text_fields[&field].selection(), 0..2);
    (router, fonts)
}

#[test]
fn a_focused_text_field_draws_caret_and_selection_before_the_masks_pop() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-field-mask-push");
    let pop = game_material(&mut world, "ui-field-mask-pop");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    world
        .add_component(
            mask,
            ComponentDesc::CanvasRenderer(renderer(Some(push), Some(pop), 4.)),
        )
        .unwrap();
    let field = node(&mut world, Some(mask));
    let (router, fonts) = selected_text_field(&world, field);
    let style = TextFieldStyle {
        caret: [1., 0., 0., 1.],
        selection: [0., 0., 1., 1.],
    };
    let layout = world.ui_layout([400, 300].into(), &router.layout).unwrap();
    let mut plan = extract_ui_layout(&world, &fonts, layout).unwrap();
    router
        .text_fields_plan(&world, &fonts, &mut plan, style)
        .unwrap();

    let rows: Vec<_> = plan
        .graphics
        .iter()
        .map(|row| (row.graphic.object, row.pop_of.is_some()))
        .collect();
    assert_eq!(
        rows,
        [(mask, false), (field, false), (mask, true)],
        "push, the field's caret and selection, pop"
    );
    let colors: Vec<_> = plan.graphics[1]
        .graphic
        .quads
        .iter()
        .map(|quad| {
            assert_eq!(quad.colors, [quad.colors[0]; 4], "one colour per quad");
            quad.colors[0]
        })
        .collect();
    assert_eq!(colors, [style.selection, style.caret]);
}

#[path = "../../world-simulation/tests/ui_font/mod.rs"]
mod test_font;

#[test]
fn pop_draw_follows_a_masked_text_last_descendant() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let push = game_material(&mut world, "ui-text-mask-push");
    let pop = game_material(&mut world, "ui-text-mask-pop");
    let root = canvas_root(&mut world);
    let mask = node(&mut world, Some(root));
    world
        .add_component(
            mask,
            ComponentDesc::CanvasRenderer(renderer(Some(push), Some(pop), 4.)),
        )
        .unwrap();
    let text_node = node(&mut world, Some(mask));
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(test_font::font()).unwrap();
    let mut text = TextRun::new(font);
    text.text = "A".into();
    world
        .add_component(text_node, ComponentDesc::Text(text))
        .unwrap();

    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    let draws = UiPresentation::from_plan(&plan);
    let push_at = draws
        .draws
        .iter()
        .position(|draw| draw.material.is_some_and(|m| m.id == push))
        .expect("the mask emits a push draw");
    let text_at = draws
        .draws
        .iter()
        .position(|draw| draw.kind == UiDrawKind::Text)
        .expect("the masked text emits a draw");
    let pop_at = draws
        .draws
        .iter()
        .position(|draw| draw.material.is_some_and(|m| m.id == pop))
        .expect("the mask emits a pop draw");
    assert!(
        push_at < text_at && text_at < pop_at,
        "push, masked text, pop order: {draws:?}"
    );
}

/// The draws of one `UI/Default` quad whose material holds `properties`, as material names.
fn ui_default_names_a_material(
    source: Option<ShaderSource>,
    properties: &[(&str, f32)],
    pop: bool,
) -> Vec<bool> {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let shader = world
        .create_shader(WorldShader {
            name: "UI/Default".into(),
            source,
        })
        .unwrap();
    let material = world.create_material(shader).unwrap();
    for (name, value) in properties {
        let property = PropertyValue::Float((*name).into(), *value);
        world
            .edit_material(material, MaterialEdit::Property(property))
            .unwrap();
    }
    let root = canvas_root(&mut world);
    let leaf = node(&mut world, Some(root));
    let drawn = renderer(Some(material), pop.then_some(material), 4.);
    world
        .add_component(leaf, ComponentDesc::CanvasRenderer(drawn))
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [8, 8]).unwrap();
    UiPresentation::from_plan(&plan)
        .draws
        .iter()
        .map(|draw| draw.material.is_some())
        .collect()
}

#[test]
fn a_ui_default_draw_names_a_material_only_when_it_uses_the_stencil() {
    let default = [
        ("_StencilComp", 8.),
        ("_Stencil", 0.),
        ("_StencilOp", 0.),
        ("_StencilWriteMask", 255.),
    ];
    let mask = [("_StencilOp", 2.), ("_StencilWriteMask", 1.)];
    let child = [("_StencilComp", 3.), ("_StencilWriteMask", 0.)];
    let unwritten = [("_StencilOp", 2.), ("_StencilWriteMask", 0.)];
    let sourced = || {
        Some(ShaderSource {
            file: "shaders.bundle".into(),
            path_id: 1,
        })
    };
    for source in [None, sourced()] {
        let names = |properties: &[(&str, f32)], pop| {
            ui_default_names_a_material(source.clone(), properties, pop)
        };
        assert_eq!(names(&default, false), [false], "default material");
        assert_eq!(names(&[], false), [false], "missing properties");
        assert_eq!(names(&unwritten, false), [false], "writes no bit");
        assert_eq!(names(&mask, false), [true], "mask");
        assert_eq!(
            names(&[("_StencilOp", 2.)], false),
            [true],
            "default write mask"
        );
        assert_eq!(names(&child, false), [true], "child");
        assert_eq!(names(&mask, true), [true, true], "mask and its pop");
    }
}
