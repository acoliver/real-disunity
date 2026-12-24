use super::*;
use crate::unity::offscreen::frame::{Attachments, DrawList, DrawRaster, Instances};
use crate::unity::offscreen::list_values;
use crate::unity::shader::PassSelector;

fn initialized_frame() -> OffscreenFrame {
    OffscreenFrame {
        globals: Arc::new(GlobalState {
            revision: 1,
            ..GlobalState::default()
        }),
        ..Default::default()
    }
}

#[test]
fn repeated_passes_share_dependencies_but_keep_individual_draw_inputs() {
    let mut frame = initialized_frame();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 1,
            mesh: MeshId(3),
            materials: Arc::default(),
            layer: 1,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    let mut record = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: (0..4)
            .map(|pass| ListDraw {
                renderer: id,
                slot: usize::from(pass == 2),
                material: (pass == 3).then_some(MaterialId(9)),
                pass: PassSelector::Index(pass).into(),
                instances: Instances::Count(1),
                per_draw: PropertyLayer::default().into(),
            })
            .collect(),
    }));
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    assert_eq!(stamp.draws.len(), 3);
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::Exact)
    );
    let independent = match &record {
        Record::Draws(list) => Record::Draws(Arc::new((**list).clone())),
        _ => unreachable!(),
    };
    assert_eq!(
        stamp.validate(
            &env,
            &mut Interned::default(),
            (&independent, &frame.globals)
        ),
        Ok(Verdict::Exact)
    );
    let mut changed = frame.clone();
    changed.renderers.get_mut(&id).unwrap().revision = 2;
    changed.renderers.get_mut(&id).unwrap().layer = 2;
    let edited = Env {
        frame: &changed,
        ..env
    };
    assert_eq!(
        stamp.validate(&edited, &mut Interned::default(), (&record, &frame.globals)),
        Err(StampMismatch::Draws)
    );
    let Record::Draws(list) = &mut record else {
        unreachable!()
    };
    Arc::make_mut(list).draws[1].instances = Instances::Count(2);
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Err(StampMismatch::List(ListMismatch::Draws))
    );
}

#[test]
fn a_refreshed_stamp_keeps_the_copy_of_a_material_whose_values_did_not_change() {
    let mut frame = initialized_frame();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 1,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(
        MaterialId(9),
        Material {
            revision: 1,
            ..Material::default()
        },
    );
    let list = Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: vec![ListDraw {
            renderer: id,
            slot: 0,
            material: None,
            pass: PassSelector::Index(0).into(),
            instances: Instances::Count(1),
            per_draw: PropertyLayer::default().into(),
        }],
    });
    let record = Record::Draws(list.clone());
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let mut stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    let held = stamp.draws[0].material.clone().unwrap().1;

    // A later build's frame holds its own equal copy of the material.
    let next = frame.clone();
    let env = Env {
        frame: &next,
        ..env
    };
    let refreshed = stamp
        .refresh(&env, &mut Interned::default(), &list)
        .unwrap();
    stamp.adopt_values(refreshed);
    assert!(Arc::ptr_eq(
        &held,
        &stamp.draws[0].material.clone().unwrap().1
    ));

    let mut changed = next.clone();
    changed.materials.get_mut(&MaterialId(9)).unwrap().revision = 2;
    changed
        .materials
        .get_mut(&MaterialId(9))
        .unwrap()
        .render_queue = 2;
    let env = Env {
        frame: &changed,
        ..env
    };
    let refreshed = stamp
        .refresh(&env, &mut Interned::default(), &list)
        .unwrap();
    stamp.adopt_values(refreshed);
    let now = stamp.draws[0].material.clone().unwrap().1;
    assert!(!Arc::ptr_eq(&held, &now));
    assert_eq!(now.render_queue, 2);
}

/// A frame with one renderer and materials 10 and 11, and a list whose two draws of the renderer
/// override their material with `ids`.
fn override_frame(eleven: Material, ids: [u64; 2]) -> (OffscreenFrame, Record) {
    let mut frame = initialized_frame();
    frame.renderers.insert(
        RendererId(7),
        Renderer {
            revision: 1,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    let ten = Material {
        revision: 1,
        shader: Some(ShaderId(4)),
        keywords: vec!["_FOG".to_owned()],
        ..Material::default()
    };
    frame.materials.insert(MaterialId(10), ten);
    frame.materials.insert(MaterialId(11), eleven);
    let draw = |id| ListDraw {
        renderer: RendererId(7),
        slot: 0,
        material: Some(MaterialId(id)),
        pass: PassSelector::Index(1).into(),
        instances: Instances::Count(1),
        per_draw: PropertyLayer::default().into(),
    };
    let record = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: ids.into_iter().map(draw).collect(),
    }));
    (frame, record)
}

/// The verdict on the list drawn with `now`, of the stamp of the one drawn with material 10.
fn verdict_after_override(eleven: Material, now: [u64; 2]) -> Result<Verdict, StampMismatch> {
    let (frame, held) = override_frame(eleven.clone(), [10, 10]);
    let (_, record) = override_frame(eleven, now);
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&held, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals))
}

fn copy_of_ten() -> Material {
    Material {
        revision: 1,
        shader: Some(ShaderId(4)),
        keywords: vec!["_FOG".to_owned()],
        ..Material::default()
    }
}

#[test]
fn a_list_whose_material_is_a_new_copy_with_the_same_content_is_reused() {
    assert_eq!(
        verdict_after_override(copy_of_ten(), [11, 11]),
        Ok(Verdict::Exact)
    );
}

#[test]
fn a_new_material_id_with_different_content_is_still_refused() {
    let mut other_shader = copy_of_ten();
    other_shader.revision = 2;
    other_shader.shader = Some(ShaderId(5));
    assert!(verdict_after_override(other_shader, [11, 11]).is_err());
    let mut other_keywords = copy_of_ten();
    other_keywords.revision = 3;
    other_keywords.keywords.clear();
    assert!(verdict_after_override(other_keywords, [11, 11]).is_err());
}

#[test]
fn draws_that_shared_a_material_must_move_to_the_same_new_one() {
    // Both draws held material 10; only one moves to the equal copy 11, so the two draws no
    // longer share a material and the held draw inputs no longer describe them.
    assert!(verdict_after_override(copy_of_ten(), [10, 11]).is_err());
}

#[test]
fn same_arc_replays_via_identity_path_without_value_compare() {
    let mut frame = initialized_frame();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 1,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: PropertyLayer::default().into(),
            slot_blocks: BTreeMap::new().into(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(
        MaterialId(9),
        Material {
            revision: 1,
            ..Material::default()
        },
    );
    let list = Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: vec![ListDraw {
            renderer: id,
            slot: 0,
            material: None,
            pass: PassSelector::Index(0).into(),
            instances: Instances::Count(1),
            per_draw: PropertyLayer::default().into(),
        }],
    });
    let record = Record::Draws(list.clone());
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::Exact)
    );
    let mut changed_list = (*list).clone();
    changed_list.draws[0].instances = Instances::Count(2);
    let changed = Record::Draws(Arc::new(changed_list));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&changed, &frame.globals)),
        Err(StampMismatch::List(ListMismatch::Draws))
    );
}

#[test]
fn nonzero_renderer_and_material_revisions_identify_unchanged_draw_inputs() {
    let mut frame = initialized_frame();
    let id = RendererId(17);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 41,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: PropertyLayer::default().into(),
            slot_blocks: BTreeMap::new().into(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(
        MaterialId(9),
        Material {
            revision: 71,
            ..Material::default()
        },
    );
    let record = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: vec![ListDraw {
            renderer: id,
            slot: 0,
            material: None,
            pass: PassSelector::Index(0).into(),
            instances: Instances::Count(1),
            per_draw: PropertyLayer::default().into(),
        }],
    }));
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();

    let unchanged = Env {
        frame: &frame,
        ..env
    };
    assert_eq!(
        stamp.validate(
            &unchanged,
            &mut Interned::default(),
            (&record, &frame.globals)
        ),
        Ok(Verdict::Exact)
    );

    let mut changed = frame.clone();
    changed.renderers.get_mut(&id).unwrap().revision = 42;
    changed.materials.get_mut(&MaterialId(9)).unwrap().revision = 72;
    let env = Env {
        frame: &changed,
        ..env
    };
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &changed.globals)),
        Ok(Verdict::Exact)
    );
}

#[test]
fn changed_nonzero_renderer_revision_still_checks_mesh_identity() {
    let mut frame = initialized_frame();
    let id = RendererId(18);
    frame.renderers.insert(
        id,
        Renderer {
            mesh: MeshId(3),
            materials: Arc::default(),
            layer: 1,
            block: PropertyLayer::default().into(),
            slot_blocks: BTreeMap::new().into(),
            per_draw: PropertyLayer::default().into(),
            revision: 1,
        },
    );
    let record = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: vec![ListDraw {
            renderer: id,
            slot: 0,
            material: None,
            pass: PassSelector::Index(0).into(),
            instances: Instances::Count(1),
            per_draw: PropertyLayer::default().into(),
        }],
    }));
    let textures = TextureTable::default();
    let meshes = MeshTable::default();
    let programs = FxHashMap::default();
    let env = Env {
        frame: &frame,
        textures: &textures,
        meshes: &meshes,
        programs: &programs,
        state_names: 0,
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    let mut changed = frame.clone();
    let renderer = changed.renderers.get_mut(&id).unwrap();
    renderer.revision = 2;
    renderer.mesh = MeshId(4);
    let env = Env {
        frame: &changed,
        ..env
    };
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &changed.globals)),
        Err(StampMismatch::Draws)
    );
}

/// A one-draw frame whose renderer and material carry `revision` when nonzero.
fn revision_frame(revision: u64) -> (OffscreenFrame, Record) {
    let mut frame = initialized_frame();
    frame.renderers.insert(
        RendererId(9),
        Renderer {
            revision,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: PropertyLayer::default().into(),
            slot_blocks: BTreeMap::new().into(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(
        MaterialId(9),
        Material {
            revision,
            ..Material::default()
        },
    );
    let record = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::default(),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: vec![ListDraw {
            renderer: RendererId(9),
            slot: 0,
            material: None,
            pass: PassSelector::Index(0).into(),
            instances: Instances::Count(1),
            per_draw: PropertyLayer::default().into(),
        }],
    }));
    (frame, record)
}

fn env_leaked(frame: &'static OffscreenFrame) -> Env<'static> {
    Env {
        frame,
        textures: Box::leak(Box::new(TextureTable::default())),
        meshes: Box::leak(Box::new(MeshTable::default())),
        programs: Box::leak(Box::new(FxHashMap::default())),
        state_names: 0,
    }
}

fn leak_frame(frame: OffscreenFrame) -> &'static OffscreenFrame {
    Box::leak(Box::new(frame))
}

fn set_float(layer: &mut PropertyLayer, name: &str, value: f32) {
    layer
        .values
        .set(name, crate::properties::PropertyValue::Float(value));
}

#[test]
fn unchanged_nonzero_revisions_validate_exact_with_no_value_compares() {
    let (frame, record) = revision_frame(7);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    list_values::take_layer_compares();
    list_values::take_material_compares();
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::Exact)
    );
    assert_eq!(
        list_values::take_layer_compares(),
        0,
        "unchanged revisions must not compare layer values"
    );
    assert_eq!(
        list_values::take_material_compares(),
        0,
        "unchanged revisions must not compare material values"
    );
}

#[test]
fn changed_revision_with_equal_values_is_exact_for_renderer_and_material() {
    let (frame, record) = revision_frame(7);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    let mut changed = (*frame).clone();
    changed.renderers.get_mut(&RendererId(9)).unwrap().revision = 8;
    changed.materials.get_mut(&MaterialId(9)).unwrap().revision = 9;
    let env = env_leaked(leak_frame(changed));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::Exact)
    );
}

#[test]
fn values_changed_only_in_what_constants_read_give_repack_values_for_renderer() {
    let (mut frame, record) = revision_frame(7);
    set_float(
        Arc::make_mut(&mut frame.renderers.get_mut(&RendererId(9)).unwrap().block),
        "_Tint",
        0.25,
    );
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::Names(Box::new(super::super::list_globals::ReadNames {
            constants: BTreeSet::from(["_Tint".to_owned()]),
            ..Default::default()
        })),
    )
    .unwrap();
    let mut changed = (*frame).clone();
    let renderer = changed.renderers.get_mut(&RendererId(9)).unwrap();
    renderer.revision = 8;
    set_float(Arc::make_mut(&mut renderer.block), "_Tint", 0.5);
    let env = env_leaked(leak_frame(changed));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::RepackValues)
    );
}

#[test]
fn a_mesh_change_gives_draws_for_renderer() {
    let (frame, record) = revision_frame(7);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    let mut changed = (*frame).clone();
    let renderer = changed.renderers.get_mut(&RendererId(9)).unwrap();
    renderer.revision = 8;
    renderer.mesh = MeshId(4);
    let env = env_leaked(leak_frame(changed));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Err(StampMismatch::Draws)
    );
}

#[test]
fn values_changed_only_in_what_constants_read_give_repack_values_for_material() {
    let (mut frame, record) = revision_frame(7);
    set_float(
        &mut frame.materials.get_mut(&MaterialId(9)).unwrap().properties,
        "_Tint",
        0.25,
    );
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::Names(Box::new(super::super::list_globals::ReadNames {
            constants: BTreeSet::from(["_Tint".to_owned()]),
            ..Default::default()
        })),
    )
    .unwrap();
    let mut changed = (*frame).clone();
    let material = changed.materials.get_mut(&MaterialId(9)).unwrap();
    material.revision = 8;
    set_float(&mut material.properties, "_Tint", 0.5);
    let env = env_leaked(leak_frame(changed));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Ok(Verdict::RepackValues)
    );
}

#[test]
fn a_material_shader_change_gives_draws_for_material() {
    let (frame, record) = revision_frame(7);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    let mut changed = (*frame).clone();
    let material = changed.materials.get_mut(&MaterialId(9)).unwrap();
    material.revision = 8;
    material.shader = Some(ShaderId(5));
    let env = env_leaked(leak_frame(changed));
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
        Err(StampMismatch::Draws)
    );
}

#[test]
fn global_revisions_gate_exact_reuse_and_keep_per_list_read_checks() {
    let (mut frame, record) = revision_frame(7);
    frame.globals = Arc::new(GlobalState {
        revision: 17,
        ..GlobalState::default()
    });
    let value = |globals: &mut GlobalState, amount| {
        globals
            .values
            .values
            .set("_Tint", crate::properties::PropertyValue::Float(amount));
    };
    value(Arc::make_mut(&mut frame.globals), 0.25);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let reads = |name: &str| {
        GlobalReads::Names(Box::new(super::super::list_globals::ReadNames {
            values: BTreeSet::from([name.to_owned()]),
            constants: BTreeSet::from([name.to_owned()]),
            ..Default::default()
        }))
    };
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        reads("_Tint"),
    )
    .unwrap();
    let mut same_revision = frame.globals.as_ref().clone();
    value(&mut same_revision, 0.75);
    let mut same_memo = Interned::default();
    assert_eq!(
        stamp.validate(&env, &mut same_memo, (&record, &same_revision)),
        Ok(Verdict::Exact)
    );
    assert_eq!(same_memo.diff_computes, 0);

    let mut changed = frame.globals.as_ref().clone();
    changed.revision = 18;
    value(&mut changed, 0.5);
    assert_eq!(
        stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
        Ok(Verdict::Repack)
    );
    let unread_stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        reads("_Other"),
    )
    .unwrap();
    assert_eq!(
        unread_stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
        Ok(Verdict::Exact)
    );

    let mut zero = frame.globals.as_ref().clone();
    zero.revision = 0;
    let mut zero_memo = Interned::default();
    assert_eq!(
        stamp.validate(&env, &mut zero_memo, (&record, &zero)),
        Ok(Verdict::Exact)
    );
    assert_eq!(zero_memo.diff_computes, 1);
}

#[test]
fn unknown_global_reads_replay_only_when_every_global_is_equal() {
    let (mut frame, record) = revision_frame(7);
    let globals = Arc::make_mut(&mut frame.globals);
    globals.revision = 17;
    globals.keywords.push("_FOG".to_owned());
    set_float(&mut globals.values, "_Tint", 0.25);
    let frame = leak_frame(frame);
    let env = env_leaked(frame);
    let stamp = ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&record, &frame.globals),
        vec![],
        GlobalReads::All,
    )
    .unwrap();
    for revision in [18, 0] {
        let mut equal = frame.globals.as_ref().clone();
        equal.revision = revision;
        let mut memo = Interned::default();
        for _ in 0..2 {
            assert_eq!(
                stamp.validate(&env, &mut memo, (&record, &equal)),
                Ok(Verdict::Exact),
                "equal globals under revision {revision}"
            );
        }
        assert_eq!(memo.diff_computes, 1);
    }

    let edits: [fn(&mut GlobalState); 4] = [
        |globals| set_float(&mut globals.values, "_Tint", 0.5),
        |globals| globals.keywords.clear(),
        |globals| {
            globals.values.none_textures.insert("_Mask".to_owned());
        },
        |globals| {
            let why = "not loaded".to_owned();
            globals.values.stand_ins.insert("_Mask".to_owned(), why);
        },
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut changed = frame.globals.as_ref().clone();
        changed.revision = 18;
        edit(&mut changed);
        assert_eq!(
            stamp.validate(&env, &mut Interned::default(), (&record, &changed)),
            Err(StampMismatch::Globals),
            "edit {index}"
        );
    }
}
