use super::*;

fn identity() -> crate::AdapterIdentity {
    crate::AdapterIdentity {
        name: "synthetic surface adapter".into(),
        class: crate::AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    }
}

#[test]
fn desktop_supplier_receives_physical_extent_instead_of_logical_window_size() {
    let logical = winit::dpi::LogicalSize::new(640_u32, 480_u32);
    let physical = logical.to_physical::<u32>(2.0);
    let mut options = crate::tests::options();
    options.size = [logical.width, logical.height];
    options.window_size_unit = crate::WindowSizeUnit::Logical;
    let mut host = RetainedHost::with_initial_content(options, move |context| {
        assert_eq!(context.adapter, &identity());
        assert_eq!(context.surface_extent, [physical.width, physical.height]);
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    host.resolve_initial_content(crate::InitialContext {
        adapter: &identity(),
        surface_extent: [physical.width, physical.height],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert_eq!(host.size(), [1280, 960]);
    assert_eq!(host.view().unwrap().unwrap().viewport().height, 960);
    assert_eq!(host.accepted_generation(), 0);
}

#[test]
fn minimized_initial_extent_is_preserved_and_rendering_remains_suspended() {
    for surface_extent in [[0, 0], [0, 480], [640, 0]] {
        let mut host =
            RetainedHost::with_initial_content(crate::tests::options(), move |context| {
                assert_eq!(context.surface_extent, surface_extent);
                Ok(SceneContent {
                    camera: crate::tests::START_CAMERA,
                    game: crate::GameRendering::default(),
                    scene: crate::tests::scene(false),
                    settings: None,
                })
            })
            .unwrap();
        host.resolve_initial_content(crate::InitialContext {
            adapter: &identity(),
            surface_extent,
            display: None,
            presentable_backends: None,
        })
        .unwrap();
        assert_eq!(host.size(), surface_extent);
        assert!(host.view().unwrap().is_none());
        assert!(
            host.input(crate::RetainedInput::Resized(surface_extent))
                .is_empty()
        );
        assert_eq!(
            host.input(crate::RetainedInput::Resized([640, 480])),
            vec![
                crate::RetainedInput::DisplayChanged {
                    scale_factor: 1.,
                    physical_size: [640, 480]
                },
                crate::RetainedInput::Resized([640, 480])
            ]
        );
        assert!(host.view().unwrap().is_some());
    }
}

#[test]
fn supplier_sees_the_monitor_before_the_first_frame() {
    let display = crate::DisplayInfo {
        physical_size: [3840, 2160],
        scale_factor: 1.5,
    };
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let record = seen.clone();
    let mut options = crate::tests::options();
    options.window_mode = crate::WindowMode::BorderlessFullscreen;
    let mut host = RetainedHost::with_initial_content(options, move |context| {
        *record.lock().unwrap() = Some(context.display);
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    host.resolve_initial_content(crate::InitialContext {
        adapter: &identity(),
        surface_extent: display.physical_size,
        display: Some(display),
        presentable_backends: None,
    })
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), Some(Some(display)));
    assert_eq!(host.size(), display.physical_size);
}

fn srgb_recipe(max_bytes: u64) -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::Srgb8],
        max_bytes,
    )
    .unwrap()
}

fn synthetic_content() -> SceneContent {
    SceneContent {
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering::default(),
        scene: crate::tests::scene(false),
        settings: None,
    }
}

fn resolve_startup(host: &mut RetainedHost, surface_extent: [u32; 2]) -> Result<(), ViewerError> {
    host.resolve_initial_content(crate::InitialContext {
        adapter: &identity(),
        surface_extent,
        display: None,
        presentable_backends: None,
    })
}

#[test]
fn supplier_startup_rejects_capture_outputs_removed_by_its_stock_declaration() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        let mut content = synthetic_content();
        let effects = content
            .scene
            .effects()
            .unwrap()
            .clone()
            .with_ssr(worldrunner_render_plan::SceneSsr {
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        content.scene = content
            .scene
            .with_objects_and_effects(vec![], Some(effects))
            .unwrap();
        content.game = crate::presentation::game_tests::replacing(
            worldrunner_render_scene::compositor::StockReplacement::REFLECTIONS,
        );
        Ok(content)
    })
    .unwrap();
    let recipe = crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::SsrConfidence],
        u64::MAX,
    )
    .unwrap();
    assert_eq!(host.request_capture_recipe(0, recipe), Ok(0));

    assert!(matches!(
        resolve_startup(&mut host, [64, 64]),
        Err(crate::ViewerError::Capture(
            crate::CaptureRequestError::FeatureUnavailable {
                output: crate::CaptureOutput::SsrConfidence
            }
        ))
    ));
}

#[test]
fn supplier_startup_rejects_recipe_over_its_limit_at_physical_extent() {
    let mut options = crate::tests::options();
    options.size = [32, 32];
    let mut host =
        RetainedHost::with_initial_content(options, |_| Ok(synthetic_content())).unwrap();
    host.request_capture_recipe(0, srgb_recipe(20_480)).unwrap();

    let result = resolve_startup(&mut host, [64, 64]);
    assert!(
        matches!(
            &result,
            Err(crate::ViewerError::Capture(
                crate::CaptureRequestError::RecipeBudget {
                    required: 49_152,
                    limit: 20_480,
                }
            ))
        ),
        "unexpected startup result: {result:?}"
    );
}

#[test]
fn supplier_startup_accepts_exact_fit_at_smaller_physical_extent() {
    let mut options = crate::tests::options();
    options.size = [64, 64];
    let mut host =
        RetainedHost::with_initial_content(options, |_| Ok(synthetic_content())).unwrap();
    host.request_capture_recipe(0, srgb_recipe(20_480)).unwrap();

    resolve_startup(&mut host, [32, 32]).unwrap();
    assert_eq!(host.size(), [32, 32]);
}

#[test]
fn concrete_startup_reserves_prestart_recipe_at_physical_extent() {
    let mut options = crate::tests::options();
    options.size = [32, 32];
    options.capture_pool = crate::CapturePoolPolicy::Fixed(98_303);
    let mut host = RetainedHost::new(crate::tests::scene(false), options).unwrap();
    host.request_capture_recipe(0, srgb_recipe(98_303)).unwrap();

    resolve_startup(&mut host, [64, 64]).unwrap();
    let _ = host.input(crate::RetainedInput::Resized([64, 64]));
    assert_eq!(host.size(), [64, 64]);
    assert_eq!(
        host.request_capture_recipe(0, srgb_recipe(98_303)),
        Err(crate::CaptureRequestError::RecipeBudget {
            required: 98_304,
            limit: 98_303,
        })
    );
}

#[test]
fn supplier_suspended_admission_uses_configured_extent_and_preserves_request_ids() {
    let mut options = crate::tests::options();
    options.size = [32, 32];
    options.capture_pool = crate::CapturePoolPolicy::Fixed(40_959);
    let mut host =
        RetainedHost::with_initial_content(options, |_| Ok(synthetic_content())).unwrap();
    assert_eq!(host.request_capture_recipe(0, srgb_recipe(20_480)), Ok(0));

    resolve_startup(&mut host, [0, 32]).unwrap();
    assert_eq!(host.size(), [0, 32]);
    assert!(host.view().unwrap().is_none());
    assert_eq!(
        host.request_capture_recipe(0, srgb_recipe(20_480)),
        Err(crate::CaptureRequestError::RecipeBudget {
            required: 40_960,
            limit: 40_959,
        })
    );

    let _ = host.input(crate::RetainedInput::Resized([64, 64]));
    assert!(host.view().unwrap().is_some());
    assert_eq!(
        host.request_capture_recipe(0, srgb_recipe(20_480)),
        Err(crate::CaptureRequestError::RecipeBudget {
            required: 49_152,
            limit: 20_480,
        })
    );
    assert_eq!(host.request_capture(0), Ok(1));
}

#[test]
fn concrete_suspended_admission_uses_configured_extent_until_resize_resumes() {
    let mut options = crate::tests::options();
    options.size = [32, 32];
    options.capture_pool = crate::CapturePoolPolicy::Fixed(100_000);
    let mut host = RetainedHost::new(crate::tests::scene(false), options).unwrap();
    let _ = host.input(crate::RetainedInput::Resized([64, 64]));
    let _ = host.input(crate::RetainedInput::Resized([64, 0]));

    assert_eq!(host.size(), [64, 0]);
    assert!(host.view().unwrap().is_none());
    assert_eq!(host.request_capture_recipe(0, srgb_recipe(20_480)), Ok(0));
    assert_eq!(host.size(), [64, 0]);
    assert!(host.view().unwrap().is_none());

    let _ = host.input(crate::RetainedInput::Resized([64, 64]));
    assert!(host.view().unwrap().is_some());
    assert_eq!(
        host.request_capture_recipe(0, srgb_recipe(20_480)),
        Err(crate::CaptureRequestError::RecipeBudget {
            required: 49_152,
            limit: 20_480,
        })
    );
    assert_eq!(host.request_capture_recipe(0, srgb_recipe(100_000)), Ok(1));
}

#[test]
fn supplier_reserves_bounded_hdr_and_native_display_on_a_wide_surface() {
    let display_bytes = 5120 * 80 * 12;
    let hdr_bytes = 4096 * 64 * 40;
    let mut options = crate::tests::options();
    options.size = [2560, 40];
    options.window_size_unit = crate::WindowSizeUnit::Logical;
    options.capture_pool = crate::CapturePoolPolicy::Fixed(display_bytes + hdr_bytes);
    let mut host =
        RetainedHost::with_initial_content(options, |_| Ok(synthetic_content())).unwrap();
    let hdr = crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::LinearHdr],
        hdr_bytes,
    )
    .unwrap();
    assert_eq!(host.request_capture_recipe(0, hdr), Ok(0));
    resolve_startup(&mut host, [5120, 80]).unwrap();
    assert_eq!(host.size(), [5120, 80]);
    assert_eq!(
        host.request_capture_recipe(0, srgb_recipe(display_bytes)),
        Ok(1)
    );
}
