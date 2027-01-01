mod effects;
mod normal_map;
mod raster;

use super::*;
use crate::{CaptureJitter, CaptureOutput, RetainedCaptureProducts, RetainedCaptureRecipe};
use worldrunner_camera::{ViewConvention, ViewHandedness};

fn convention(handedness: ViewHandedness) -> ViewConvention {
    ViewConvention { handedness }
}

fn scene() -> RenderScene {
    scene_with_screen_effects(true)
}

/// Without screen effects, occlusion keeps zero strength: its prepass still supplies the normals.
fn scene_with_screen_effects(enabled: bool) -> RenderScene {
    let base = basis_scene();
    let initial = base.effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *initial.sky(),
        sun: *initial.sun(),
        ambient: *initial.ambient(),
        shadows: SceneShadowCascades::camera_splits(vec![2000, 4000, 8000], 100_000).unwrap(),
        camera: *initial.camera(),
        grading: *initial.grading(),
        post: vec![],
        anti_alias: *initial.anti_alias(),
        ssao: Some(SceneSsao {
            receiver: worldrunner_render_plan::SceneSsaoReceiver::Nearest,
            depth_footprint: SceneSsaoDepthFootprint::default(),
            kernel: SceneSsaoKernel::Hemisphere,
            filter: SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: if enabled { 1_000_000 } else { 0 },
            horizon_angle_millidegrees: 90_000,
        }),
    })
    .unwrap()
    .with_ssr(SceneSsr {
        enabled,
        max_steps: 8,
        ..Default::default()
    })
    .unwrap();
    let object = base.geometry().objects()[0];
    base.with_objects_and_effects(
        vec![SceneObject::new(
            SceneTransform::from_uniform_scale([-400, 0, 0], 400_000),
            object.mesh(),
            object.material(),
        )],
        Some(effects),
    )
    .unwrap()
}

fn recipe() -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![
            CaptureOutput::Srgb8,
            CaptureOutput::LinearHdr,
            CaptureOutput::Depth,
            CaptureOutput::Normals,
            CaptureOutput::AmbientOcclusion,
            CaptureOutput::SsrConfidence,
        ],
        4 * 1024 * 1024,
    )
    .unwrap()
}

fn products(
    run: &mut WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
) -> RetainedCaptureProducts {
    products_with_recipe(run, events, recipe())
}

fn products_with_recipe(
    run: &mut WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    recipe: RetainedCaptureRecipe,
) -> RetainedCaptureProducts {
    let generation = run.host().accepted_generation();
    let id = run
        .host_mut()
        .request_capture_recipe(generation, recipe)
        .unwrap();
    let mut watchdog =
        CaptureWatchdog::new(run, format!("camera capture {id} generation {generation}"));
    loop {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        let products = events.borrow().iter().find_map(|event| match event {
            RetainedEvent::Capture {
                id: actual,
                generation: actual_generation,
                outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
            } if *actual == id => {
                assert_eq!(*actual_generation, generation);
                Some(products.clone())
            }
            _ => None,
        });
        watchdog.check(run, products.is_some());
        if let Some(products) = products {
            return *products;
        }
        std::thread::yield_now();
    }
}

fn set_camera(run: &mut WindowlessRetained<'_>, handedness: ViewHandedness) {
    let options = crate::tests::options();
    run.host_mut()
        .apply(RetainedUpdate::Camera {
            pose: options.pose,
            lens: options.camera,
            convention: convention(handedness),
        })
        .unwrap();
}

fn assert_geometry_mirrored(
    right: &RetainedCaptureProducts,
    left: &RetainedCaptureProducts,
    scene: &RenderScene,
) {
    let right_depth = right.depth.as_ref().unwrap();
    let width = usize::try_from(right_depth.viewport.width).unwrap();
    let height = usize::try_from(right_depth.viewport.height).unwrap();
    raster::assert_depth_mirrored(right, left, scene);
    let normals = left.normals.as_ref().unwrap();
    let mut covered = 0;
    for y in 0..height {
        for x in 0..width {
            let reflected = y * width + width - 1 - x;
            if normals.pixels[reflected][3] > 0.0 {
                covered += 1;
                assert!(normals.pixels[reflected][2] > 0.0);
                let reference = right.normals.as_ref().unwrap().pixels[y * width + x];
                let actual = normals.pixels[reflected];
                for channel in 0..4 {
                    assert!(
                        (reference[channel] - actual[channel]).abs() < 0.002,
                        "normal mismatch at {x},{y}: {reference:?} versus {actual:?}"
                    );
                }
            }
        }
    }
    assert!(covered > width);
    for products in [right, left] {
        let image = products.srgb8.as_ref().unwrap();
        let background = &image.pixels[..4];
        assert!(
            image
                .pixels
                .chunks_exact(4)
                .filter(|pixel| *pixel != background)
                .count()
                > width
        );
    }
}

#[test]
fn retained_camera_conventions_preserve_culling_metadata_shadows_resize_and_fixed_capture() {
    for shadows in [
        None,
        Some(crate::renderer::retained_tests::shadow_settings()),
    ] {
        let mut driver = Driver::default();
        let events = driver.events.clone();
        let host = camera_host(shadows);
        let mut run = host.windowless(&mut driver, None).unwrap();
        for size in [[64, 64], [48, 32]] {
            run.resize(size).unwrap();
            set_camera(&mut run, ViewHandedness::RightHanded);
            let right = products(&mut run, &events);
            set_camera(&mut run, ViewHandedness::DirectXLeftHanded);
            let left = products(&mut run, &events);
            assert_geometry_mirrored(&right, &left, &scene());
            assert_eq!(left, products(&mut run, &events));
            assert_eq!(
                run.host()
                    .view()
                    .unwrap()
                    .unwrap()
                    .resolved_view()
                    .convention(),
                convention(ViewHandedness::DirectXLeftHanded)
            );
            assert_eq!(
                run.host().ready_generation(),
                run.host().accepted_generation()
            );
        }
        run.shutdown().unwrap();
    }
}

#[test]
fn both_camera_conventions_cull_mesh_and_terrain_undersides() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let host = camera_host(None);
    let mut run = host.windowless(&mut driver, None).unwrap();
    for handedness in [
        ViewHandedness::RightHanded,
        ViewHandedness::DirectXLeftHanded,
    ] {
        run.host_mut()
            .apply(RetainedUpdate::Camera {
                pose: worldrunner_render_scene::CameraPose {
                    eye_millimeters: [0, -3000, -2000],
                    target_millimeters: [0; 3],
                },
                lens: crate::tests::options().camera,
                convention: convention(handedness),
            })
            .unwrap();
        assert!(
            products(&mut run, &events)
                .normals
                .unwrap()
                .pixels
                .iter()
                .all(|normal| normal[3] == 0.0)
        );
    }
    run.shutdown().unwrap();
}

fn camera_host(
    shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
) -> RetainedHost {
    RetainedHost::new(
        scene(),
        crate::ViewerOptions {
            shadows,
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: crate::GameRendering::default(),
            frame_profile: crate::FrameProfile::Hdr {
                samples: 1,
                tone_map: crate::ToneMap::Reinhard,
            },
            ..crate::tests::options()
        },
    )
    .unwrap()
}

fn basis_scene() -> RenderScene {
    let base = crate::renderer::retained_tests::terrain_source();
    let lod = &base.geometry().meshes()[0].lods()[0];
    let vertices = lod
        .vertices()
        .iter()
        .copied()
        .map(|mut vertex| {
            vertex.tangent_micro = Some([1_000_000, 0, 0, 1_000_000]);
            vertex.texcoord_micro = [
                (vertex.position_millimeters[0] + 1000) * 500,
                (vertex.position_millimeters[1] + 1000) * 500,
            ];
            vertex
        })
        .collect();
    let mesh = SceneMesh::new(vec![
        SceneMeshLod::new(0, vertices, lod.indices().to_vec(), None).unwrap(),
    ])
    .unwrap();
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: SceneGeometry::new(vec![mesh], base.geometry().objects().to_vec()).unwrap(),
        terrain: base.terrain().cloned(),
        effects: base.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn retained_capture_decodes_gather_ao() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut host = camera_host(None);
    let effects = host.scene().effects().unwrap().clone();
    let mut ao = *effects.ssao().unwrap();
    ao.receiver = worldrunner_render_plan::SceneSsaoReceiver::DepthAwareGather;
    host.apply(RetainedUpdate::Settings(Box::new(
        SceneEffects::new(SceneEffectsParts {
            water: None,
            sky: *effects.sky(),
            sun: *effects.sun(),
            ambient: *effects.ambient(),
            shadows: effects.shadows().clone(),
            camera: *effects.camera(),
            grading: *effects.grading(),
            post: vec![],
            anti_alias: *effects.anti_alias(),
            ssao: Some(ao),
        })
        .unwrap()
        .with_ssr(*effects.ssr().unwrap())
        .unwrap(),
    )))
    .unwrap();
    let mut run = host.windowless(&mut driver, None).unwrap();
    let captured = products(&mut run, &events);
    let ao = captured.ambient_occlusion.unwrap();
    assert_eq!(ao.pixels.len(), 64 * 64);
    assert!(
        ao.pixels
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    );
    assert!(ao.pixels.iter().any(|v| *v > 0.0));
    run.shutdown().unwrap();
}
