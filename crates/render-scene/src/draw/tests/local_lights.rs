use super::*;
use crate::offscreen::{OffscreenTarget, RgbaImage, capture_scene};
use worldrunner_render_plan::{
    SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneSpotCone,
    SceneTint,
};

fn local(color: [u32; 3]) -> SceneLocalLightParts {
    SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters: [0, 0, 500],
        color: SceneTint::new(color).unwrap(),
        intensity_micro: 2_000_000,
        range_millimeters: 720,
        decay_micro: 1_000_000,
        specular_scale_micro: 1_000_000,
        layer_mask: u32::MAX,
    }
}

fn placement(transform: SceneTransform) -> SceneObject {
    SceneObject::new(
        transform,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
}

fn light_set(parts: impl IntoIterator<Item = SceneLocalLightParts>) -> SceneLocalLights {
    SceneLocalLights::new(
        parts
            .into_iter()
            .map(|part| SceneLocalLight::new(part).unwrap())
            .collect(),
    )
    .unwrap()
}

fn dark_scene(
    alpha: SceneAlphaMode,
    objects: Vec<SceneObject>,
    lights: SceneLocalLights,
) -> RenderScene {
    let black = SceneColor {
        red: 0,
        green: 0,
        blue: 0,
    };
    let mut parts = effect_parts();
    parts.sky = SceneSky::ProceduralHemisphere {
        zenith: black,
        horizon: black,
    };
    parts.sun.irradiance_micro = 0;
    parts.ambient = SceneAmbient {
        sky_irradiance_micro: 0,
        ground_irradiance_micro: 0,
    };
    RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![white_texture()], vec![material(alpha, false)])
            .unwrap(),
        geometry: SceneGeometry::new(vec![quad()], objects).unwrap(),
        terrain: None,
        effects: Some(SceneEffects::new(parts).unwrap()),
    })
    .unwrap()
    .with_local_lights(lights)
    .unwrap()
}

fn floor(alpha: SceneAlphaMode, lights: SceneLocalLights) -> RenderScene {
    dark_scene(alpha, vec![placement(SceneTransform::IDENTITY)], lights)
}

fn test_view() -> SceneView {
    SceneView::new(
        pose(),
        camera(),
        Viewport {
            width: TARGET,
            height: TARGET,
        },
    )
    .unwrap()
}

fn pixel(image: &RgbaImage, x: usize, y: usize) -> [u8; 3] {
    let start = (y * usize::try_from(image.viewport.width).unwrap() + x) * 4;
    image.pixels[start..start + 3].try_into().unwrap()
}

fn assert_red(rgb: [u8; 3]) {
    assert!(
        rgb[0] > 120 && rgb[1] < 5 && rgb[2] < 5,
        "expected bright red: {rgb:?}"
    );
}

#[test]
fn point_lights_a_dark_floor_only_within_range() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();

    let scene = floor(
        SceneAlphaMode::Opaque,
        light_set([local([1_000_000, 0, 0])]),
    );
    let image = capture_scene(&context, &scene, &test_view()).unwrap();
    assert_red(pixel(&image, 32, 32));
    assert_eq!(pixel(&image, 47, 32), [0; 3]);
}

#[test]
fn cpu_local_light_diagnostics_leave_gpu_pipeline_and_output_unchanged() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = floor(
        SceneAlphaMode::Opaque,
        light_set([local([1_000_000, 0, 0])]),
    );
    let view = test_view();
    let before = capture_scene(&context, &scene, &view).unwrap();
    let _statistics = crate::draw::LocalLightFrameStatistics::from_lights(
        &light_set([local([1_000_000, 0, 0])]),
        0,
    );
    let after = capture_scene(&context, &scene, &view).unwrap();
    assert_eq!(before.pixels, after.pixels);
}

#[test]
fn spotlight_leaves_the_masked_floor_dark_outside_its_cone() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let light = SceneLocalLightParts {
        kind: SceneLocalLightKind::Spot(
            SceneSpotCone::new(
                SceneDirection::new([0, 0, -1_000_000]).unwrap(),
                15_000,
                25_000,
                2_000_000,
            )
            .unwrap(),
        ),
        range_millimeters: 2000,
        ..local([1_000_000; 3])
    };
    let scene = floor(
        SceneAlphaMode::Mask {
            cutoff_micro: 500_000,
        },
        light_set([light]),
    );
    let image = capture_scene(&context, &scene, &test_view()).unwrap();
    assert!(pixel(&image, 32, 32).iter().all(|&channel| channel > 120));
    assert_eq!(pixel(&image, 43, 32), [0; 3]);
}

#[test]
fn masks_distinguish_objects_in_the_same_batch() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let layer = 1 << 31;
    let objects = [(-500, layer), (500, 1)]
        .into_iter()
        .map(|(x, mask)| {
            placement(SceneTransform::from_uniform_scale([x, 0, 0], 400_000))
                .with_light_layer_mask(mask)
        })
        .collect();
    let light = SceneLocalLightParts {
        range_millimeters: 1600,
        layer_mask: layer,
        ..local([1_000_000, 0, 0])
    };
    let scene = dark_scene(SceneAlphaMode::Opaque, objects, light_set([light]));
    let image = capture_scene(&context, &scene, &test_view()).unwrap();
    assert_red(pixel(&image, 22, 32));
    assert_eq!(pixel(&image, 42, 32), [0; 3]);
}

#[test]
fn sixty_four_lights_reach_the_second_candidate_word() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut lights = vec![
        SceneLocalLightParts {
            layer_mask: 2,
            ..local([0, 1_000_000, 0])
        };
        63
    ];
    lights.push(SceneLocalLightParts {
        layer_mask: 1,
        ..local([1_000_000, 0, 0])
    });
    let scene = dark_scene(
        SceneAlphaMode::Opaque,
        vec![placement(SceneTransform::IDENTITY).with_light_layer_mask(1)],
        light_set(lights),
    );
    let image = capture_scene(&context, &scene, &test_view()).unwrap();
    assert_red(pixel(&image, 32, 32));
}

#[test]
fn light_255_is_the_only_light_reaching_the_sample() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut lights = vec![
        SceneLocalLightParts {
            layer_mask: 2,
            ..local([0, 1_000_000, 0])
        };
        worldrunner_render_plan::MAXIMUM_LOCAL_LIGHTS - 1
    ];
    lights.push(SceneLocalLightParts {
        layer_mask: 1,
        ..local([1_000_000, 0, 0])
    });
    let scene = dark_scene(
        SceneAlphaMode::Opaque,
        vec![placement(SceneTransform::IDENTITY).with_light_layer_mask(1)],
        light_set(lights),
    );
    let image = capture_scene(&context, &scene, &test_view()).unwrap();
    assert_red(pixel(&image, 32, 32));
    assert_eq!(pixel(&image, 47, 32), [0; 3]);
}

#[test]
fn resident_light_set_changes_colour_and_can_be_cleared() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = floor(
        SceneAlphaMode::Opaque,
        light_set([local([1_000_000, 0, 0])]),
    );
    let view = test_view();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.set_frame(
        context.submission(),
        FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let mut capture =
        |gpu: &mut SceneGpu| pixel(&target.render(&context, gpu, &pipelines).unwrap(), 32, 32);
    assert_red(capture(&mut gpu));
    gpu.set_local_lights(&light_set([local([0, 1_000_000, 0])]));
    let [red, green, blue] = capture(&mut gpu);
    assert!(
        red < 5 && green > 120 && blue < 5,
        "expected bright green: {red}, {green}, {blue}"
    );
    gpu.set_local_lights(&light_set([]));
    assert_eq!(capture(&mut gpu), [0; 3]);
}

mod linear_hdr;
mod room;

mod diagnostics;
