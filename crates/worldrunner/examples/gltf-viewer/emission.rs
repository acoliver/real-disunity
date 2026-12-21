use super::{tests, *};
use serde_json::json;
use worldrunner::scene::{
    gpu::{
        OrthographicLens, Viewport,
        compositor::{ColorDepth, FrameRenderer, PrefixScene},
        draw::{PreparedScene, SceneGpu},
        frame::FrameUniform,
        offscreen::{LinearRgbaImage, OffscreenTarget},
        renderer::{ScenePipelineOptions, ScenePipelines},
    },
    post::{AttachmentView, FrameConfig, Readback, ResourceRef, ToneMap},
};

const SIZE: u32 = 32;
const TEXEL: [u8; 4] = [160, 37, 227, 255];

fn textured_fixture() -> Vec<u8> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&TEXEL)
        .unwrap();
    // The existing triangle has 36 bytes of POSITION data and no UVs.
    let mut data = [0.0_f32, 0.0, 1.0, 0.0, 0.0, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let png_offset = 36 + data.len();
    data.extend_from_slice(&png);
    tests::extend_fixture(&data, |doc| {
        doc["extensionsUsed"] = json!(["KHR_materials_emissive_strength"]);
        doc["buffers"][0]["byteLength"] = json!(36 + data.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer": 0, "byteOffset": 36, "byteLength": 24}),
            json!({"buffer": 0, "byteOffset": png_offset, "byteLength": png.len()}),
        ]);
        doc["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"}));
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["attributes"]["TEXCOORD_0"] = json!(1);
        primitive["material"] = json!(0);
        doc["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
        doc["textures"] = json!([{"source": 0}]);
        doc["materials"] = json!([{
            "emissiveFactor": [0.8, 0.25, 0.125],
            "emissiveTexture": {"index": 0},
            "extensions": {"KHR_materials_emissive_strength": {"emissiveStrength": 6}}
        }]);
    })
}

#[test]
fn lossy_gltf_emission_uses_decoded_red_times_effective_rgb() {
    let asset = worldrunner::gltf::load_glb(&textured_fixture(), tests::engine_options()).unwrap();
    let (scene, _) = prepare(asset.into_parts()).unwrap();
    let context = pollster::block_on(GpuContext::request(&DeviceRequest::default())).unwrap();
    let image = draw_hdr(&context, &scene);

    let linear_red = ((f32::from(TEXEL[0]) / 255.0 + 0.055) / 1.055).powf(2.4);
    // Factor [0.8, 0.25, 0.125] times strength 6 stays under the 64.0 emission bound.
    let expected = [4.8, 1.5, 0.75].map(|channel| linear_red * channel);
    // The camera looks at the interior of the imported triangle near its centroid.
    for y in 14..18 {
        for x in 14..18 {
            let actual = image.pixels[y * 32 + x];
            assert!(
                expected
                    .into_iter()
                    .zip(actual)
                    .all(|(want, got)| (want - got).abs() < 0.006),
                "HDR pixel ({x}, {y}): expected {expected:?}, got {actual:?}"
            );
        }
    }
}

fn draw_hdr(context: &GpuContext, scene: &RenderScene) -> LinearRgbaImage {
    let size = [SIZE; 2];
    let format = OffscreenTarget::SCENE_FORMAT;
    let viewport = Viewport {
        width: SIZE,
        height: SIZE,
    };
    let view = SceneView::orthographic(
        worldrunner::scene::gpu::CameraPose {
            eye_millimeters: [2333, -3000, 333],
            target_millimeters: [2333, 0, 333],
        },
        OrthographicLens {
            vertical_half_extent_meters: 0.5,
            near_meters: 0.1,
            far_meters: 10.0,
        },
        [0.0, 0.0, 1.0],
        viewport,
    )
    .unwrap();
    let mut frame = FrameUniform::new(&view, scene.effects()).unwrap();
    frame.sun_irradiance = worldrunner::glam::Vec3::ZERO;
    frame.ambient_sky = worldrunner::glam::Vec3::ZERO;
    frame.ambient_ground = worldrunner::glam::Vec3::ZERO;
    let device = context.device();
    let submission = context.submission();
    let pipelines = ScenePipelines::new(device, ScenePipelineOptions::new(format, 1)).unwrap();
    let mut gpu = SceneGpu::upload(
        device,
        submission,
        PreparedScene::new(scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    let mut renderer = FrameRenderer::hdr(
        context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("emission HDR"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("emission depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let mut encoder = submission.begin(device).unwrap();
    renderer
        .encoding()
        .encode_scene(
            device,
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            frame,
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let bytes = Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new(size, format, 1),
        100_000,
    )
    .unwrap()
    .read(device, submission, color.texture())
    .unwrap();
    LinearRgbaImage::from_native(viewport, format, &bytes).unwrap()
}
