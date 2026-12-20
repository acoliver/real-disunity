use super::*;
use crate::unity::offscreen::frame::{Attachments, DrawList, DrawRaster, Instances};
use crate::unity::shader::PassSelector;

#[test]
fn repeated_passes_share_dependencies_but_keep_individual_draw_inputs() {
    let mut frame = OffscreenFrame::default();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 0,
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
    let mut frame = OffscreenFrame::default();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 0,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(MaterialId(9), Material::default());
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
    let mut frame = OffscreenFrame::default();
    frame.renderers.insert(
        RendererId(7),
        Renderer {
            revision: 0,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    let ten = Material {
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
    other_shader.shader = Some(ShaderId(5));
    assert!(verdict_after_override(other_shader, [11, 11]).is_err());
    let mut other_keywords = copy_of_ten();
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
    let mut frame = OffscreenFrame::default();
    let id = RendererId(7);
    frame.renderers.insert(
        id,
        Renderer {
            revision: 0,
            mesh: MeshId(3),
            materials: Arc::new(vec![MaterialId(9)]),
            layer: 1,
            block: PropertyLayer::default().into(),
            slot_blocks: BTreeMap::new().into(),
            per_draw: PropertyLayer::default().into(),
        },
    );
    frame.materials.insert(MaterialId(9), Material::default());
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
    let mut frame = OffscreenFrame::default();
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
    let mut frame = OffscreenFrame::default();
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
