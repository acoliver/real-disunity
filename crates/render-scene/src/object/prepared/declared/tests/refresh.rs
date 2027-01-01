use super::*;

#[test]
fn failed_refresh_keeps_all_tables_and_resolutions() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().expect("test device");
    let census = context.submission().census().clone();
    let authority = context.submission().clone();
    let unpack = DeclaredUnpack::new(
        context.device(),
        &census,
        &worldrunner_render_plan::RenderScene::new(worldrunner_render_plan::SceneParts {
            resources: worldrunner_render_plan::SceneResources::new(Vec::new(), Vec::new())
                .expect("empty resources"),
            geometry: worldrunner_render_plan::SceneGeometry::new(Vec::new(), Vec::new())
                .expect("empty geometry"),
            terrain: None,
            effects: None,
        })
        .expect("empty scene"),
    )
    .expect("unpack");
    let mut second_format = position_format();
    second_format.name = "position-second".into();
    let mut objects = PreparedObjects::new(authority, Vec::new(), None)
        .declaring(&[position_format(), second_format], unpack);
    let mut programs = GameMaterialPrograms::default();
    for (format, handle) in [(0, 0), (1, 1)] {
        let mut imports = GameMaterialImports::default();
        imports.insert(
            EngineSemantic::named("game.albedo"),
            GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(
                handle,
            )),
        );
        programs.register(GameMaterialProgram::new(format, stages()).with_imports(1, imports));
    }
    let resident = [texture(context.device()), texture(context.device())];
    objects
        .set_game_programs(&programs, context.device(), &census, &resident)
        .unwrap();
    let first_table = objects.declared.materials[&(0, 0)].tables[&1].clone();
    let resolutions = objects.declared_import_resolutions().to_vec();
    let Err(error) = objects.prepare_declared_import_refresh(&resident[..1]) else {
        panic!("missing texture should refuse refresh");
    };
    assert!(matches!(
        error,
        GameProgramError::UnknownResidentTexture { texture: 1, .. }
    ));
    assert_eq!(objects.declared.materials[&(0, 0)].tables[&1], first_table);
    assert_eq!(objects.declared_import_resolutions(), resolutions);
}

#[test]
fn declared_texture_refresh_reuses_buffers_and_rebinds_kept_imports() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let first = texture(&device);
    let second = texture(&device);
    let semantic = EngineSemantic::named("game.albedo");
    let mut imports = GameMaterialImports::default();
    imports.insert(
        semantic.clone(),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(0)),
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(input_program().with_imports(1, imports));
    objects
        .set_game_programs(&programs, &device, &census, &[first])
        .unwrap();
    objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 2,
                bytes: Arc::from(vec![0xA5_u8; 16]),
            }],
        )
        .unwrap();
    objects.authority().wait_submitted().unwrap();
    let material = &objects.declared.materials[&(0, 0)];
    let old = material.tables[&1].get(&semantic).unwrap().clone();
    let instance = material.instance_data.as_ref().unwrap().resource();
    let constants = material.frame_constants.as_ref().unwrap().buffer.resource();
    let instance_bytes = read_buffer(objects.authority(), &device, &instance);
    let constant_bytes = read_buffer(objects.authority(), &device, &constants);
    let before = census.snapshot();
    let refresh = objects.prepare_declared_import_refresh(&[second]).unwrap();
    objects.install_declared_import_refresh(refresh);
    let material = &objects.declared.materials[&(0, 0)];
    let fresh = material.tables[&1].get(&semantic).unwrap();
    assert_ne!(old, *fresh, "the declared table follows replacement");
    assert_eq!(
        material.instance_data.as_ref().unwrap().resource(),
        instance
    );
    assert_eq!(
        material.frame_constants.as_ref().unwrap().buffer.resource(),
        constants
    );
    assert_eq!(
        census.snapshot(),
        before,
        "refresh allocates no input buffers"
    );
    assert_eq!(
        read_buffer(objects.authority(), &device, &instance),
        instance_bytes
    );
    assert_eq!(
        read_buffer(objects.authority(), &device, &constants),
        constant_bytes
    );
}
