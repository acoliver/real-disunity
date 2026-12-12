mod caster_invalidation;
mod fitted_shadows;
mod regressions;
mod ssr_schedule;
mod summary;
mod taa_readback;

use super::*;
use crate::offscreen::{RgbaImage, capture_scene};
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, TexelFormat};

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];
const GRAY: [u8; 4] = [64, 64, 64, 255];

fn texel(color: [u8; 4]) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: color.into(),
    }
}

fn mesh_box() -> SceneMesh {
    const POINTS: [[i64; 3]; 8] = [
        [-850, -850, -850],
        [850, -850, -850],
        [850, 850, -850],
        [-850, 850, -850],
        [-850, -850, 850],
        [850, -850, 850],
        [850, 850, 850],
        [-850, 850, 850],
    ];
    let faces = [
        ([0, 1, 5, 4], [0, -MICRO, 0]),
        ([1, 2, 6, 5], [MICRO, 0, 0]),
        ([2, 3, 7, 6], [0, MICRO, 0]),
        ([3, 0, 4, 7], [-MICRO, 0, 0]),
        ([4, 5, 6, 7], [0, 0, MICRO]),
        ([3, 2, 1, 0], [0, 0, -MICRO]),
    ];
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (face, normal_micro) in faces {
        let base = u32::try_from(vertices.len()).unwrap();
        vertices.extend(face.map(|i| SceneVertex {
            position_millimeters: POINTS[i],
            normal_micro,
            texcoord_micro: [0, 0],
            tangent_micro: None,
        }));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }
    SceneMesh::new(vec![SceneMeshLod::new(0, vertices, indices, None).unwrap()]).unwrap()
}

#[derive(Clone, Copy)]
struct Surface {
    color: [u8; 4],
    mode: SceneAlphaMode,
    alpha: u32,
    z: i64,
    scale: i64,
    mesh: u32,
    double_sided: bool,
}

fn opaque(color: [u8; 4], z: i64) -> Surface {
    Surface {
        color,
        z,
        mode: SceneAlphaMode::Opaque,
        alpha: 1_000_000,
        scale: 1_000_000,
        mesh: 0,
        double_sided: false,
    }
}

fn blend(color: [u8; 4], z: i64, kind: SceneBlendKind) -> Surface {
    Surface {
        mode: SceneAlphaMode::Blend(SceneBlend::new(kind)),
        alpha: 500_000,
        ..opaque(color, z)
    }
}

fn fixture(surfaces: &[Surface], lit: bool) -> RenderScene {
    fixture_with_effects(surfaces, lit, effect_parts())
}

fn fixture_with_effects(
    surfaces: &[Surface],
    lit: bool,
    mut parts: SceneEffectsParts,
) -> RenderScene {
    let black = SceneColor {
        red: 0,
        green: 0,
        blue: 0,
    };
    parts.sky = SceneSky::ProceduralHemisphere {
        zenith: black,
        horizon: black,
    };
    parts.sun.direction = SceneDirection::new([480_000, -640_000, 600_000]).unwrap();
    parts.sun.irradiance_micro = if lit { 2_000_000 } else { 0 };
    let ambient = if lit { 350_000 } else { 0 };
    parts.ambient = SceneAmbient {
        sky_irradiance_micro: ambient,
        ground_irradiance_micro: ambient,
    };
    let mut textures = vec![texel(WHITE)];
    let (materials, objects) = surfaces
        .iter()
        .enumerate()
        .map(|(index, surface)| {
            textures.push(texel(surface.color));
            let material = SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(u32::try_from(index + 1).unwrap()),
                normal: None,
                roughness_metallic: None,
                ambient_occlusion: None,
                self_illumination: (!lit).then(|| TextureHandle::from_raw(0)),
                roughness_micro: 800_000,
                metalness_micro: 0,
                alpha_mode: surface.mode,
                double_sided: surface.double_sided,
            })
            .unwrap()
            .with_alpha_factor(surface.alpha)
            .unwrap();
            let object = SceneObject::new(
                SceneTransform::from_uniform_scale([0, 0, surface.z], surface.scale),
                MeshHandle::from_raw(surface.mesh),
                MaterialHandle::from_raw(u32::try_from(index).unwrap()),
            );
            (material, object)
        })
        .unzip();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, materials).unwrap(),
        geometry: SceneGeometry::new(vec![quad(), reversed_quad(), mesh_box()], objects).unwrap(),
        terrain: None,
        effects: Some(SceneEffects::new(parts).unwrap()),
    })
    .unwrap()
}

fn view(pose: CameraPose, edge: u32) -> SceneView {
    SceneView::new(
        pose,
        camera(),
        Viewport {
            width: edge,
            height: edge,
        },
    )
    .unwrap()
}

fn capture(context: &GpuContext, surfaces: &[Surface]) -> RgbaImage {
    capture_scene(
        context,
        &fixture(surfaces, false),
        &view(overhead_pose(), TARGET),
    )
    .unwrap()
}

fn pixel(image: &RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * image.viewport.width + x) * 4) as usize;
    image.pixels[i..i + 3].try_into().unwrap()
}

fn expect_rgb(actual: [u8; 3], linear: [f32; 3]) {
    let expected = linear.map(|x| {
        let srgb = if x <= 0.003_130_8 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (255.0 * srgb).round()
    });
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, e)| (f32::from(a) - e).abs() <= 2.0),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn red_over_white_is_pink_only_at_the_overlap() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let back = Surface {
        scale: 2_500_000,
        ..opaque(WHITE, 0)
    };
    let front = blend(RED, 1_000, SceneBlendKind::Straight);
    let image = capture(&context, &[front, back]);
    expect_rgb(pixel(&image, 32, 32), [1., 0.5, 0.5]);
    expect_rgb(pixel(&image, 49, 32), [1.; 3]);
}

#[test]
fn submission_order_does_not_change_depth_order() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let back = blend(BLUE, 0, SceneBlendKind::Straight);
    let front = blend(RED, 1_000, SceneBlendKind::Straight);
    let a = capture(&context, &[back, front]);
    let b = capture(&context, &[front, back]);
    assert_eq!(a, b);
    expect_rgb(pixel(&a, 32, 32), [0.5, 0., 0.25]);
}

#[test]
fn opaque_box_occludes_blended_quad() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cube = Surface {
        mesh: 2,
        ..opaque(WHITE, 1_000)
    };
    let back = Surface {
        scale: 2_400_000,
        ..blend(RED, 0, SceneBlendKind::Straight)
    };
    let image = capture(&context, &[back, cube]);
    expect_rgb(pixel(&image, 32, 32), [1.; 3]);
    expect_rgb(pixel(&image, 49, 32), [0.5, 0., 0.]);
}

#[test]
fn premultiplied_and_additive_obey_their_blend_equations() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let back = opaque(GRAY, 0);
    let gray = 64. / 255.;
    for (kind, expected) in [
        (
            SceneBlendKind::Premultiplied,
            [0.5 + gray / 2., gray / 2., gray / 2.],
        ),
        (SceneBlendKind::Additive, [0.5 + gray, gray, gray]),
    ] {
        let image = capture(&context, &[back, blend(RED, 1_000, kind)]);
        expect_rgb(pixel(&image, 32, 32), expected);
    }
}

#[test]
fn double_sided_blend_draws_the_reverse_face() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let back = Surface {
        mesh: 1,
        ..blend(RED, 1_000, SceneBlendKind::Straight)
    };
    assert_eq!(pixel(&capture(&context, &[back]), 32, 32), [0; 3]);
    let two = Surface {
        double_sided: true,
        ..back
    };
    expect_rgb(pixel(&capture(&context, &[two]), 32, 32), [0.5, 0., 0.]);
}

#[test]
fn capture_glass() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let red_box = Surface {
        mesh: 2,
        ..opaque([225, 14, 8, 255], 0)
    };
    let glass = Surface {
        alpha: 350_000,
        scale: 1_250_000,
        ..blend([88, 169, 255, 255], 1_180, SceneBlendKind::Straight)
    };
    let pose = CameraPose {
        eye_millimeters: [2_900, -4_400, 4_800],
        target_millimeters: [0, 0, 350],
    };
    let image = capture_scene(
        &context,
        &fixture(&[red_box, glass], true),
        &view(pose, 640),
    )
    .unwrap();
    let without = capture_scene(&context, &fixture(&[red_box], true), &view(pose, 640)).unwrap();
    let box_through_glass = image
        .pixels
        .chunks_exact(4)
        .zip(without.pixels.chunks_exact(4))
        .filter(|(glass, bare)| {
            bare[0] > bare[2].saturating_add(25)
                && glass[0] > 20
                && glass[2] > bare[2].saturating_add(20)
        })
        .count();
    assert!(
        box_through_glass > 1_000,
        "only {box_through_glass} box pixels show glass"
    );
    if let Some(path) = std::env::var_os("RD_BLEND_CAPTURE") {
        let output = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut encoder = png::Encoder::new(output, image.viewport.width, image.viewport.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&image.pixels)
            .unwrap();
    }
}

#[test]
fn retained_edits_change_the_next_frames_composite() {
    use crate::offscreen::OffscreenTarget;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = fixture(
        &[
            blend(BLUE, 0, SceneBlendKind::Straight),
            blend(RED, 1_000, SceneBlendKind::Straight),
        ],
        false,
    );
    let view = view(overhead_pose(), TARGET);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.set_frame(
        context.submission(),
        FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let handles: Vec<_> = gpu.instance_handles().collect();
    let red = gpu.instance(handles[1]).unwrap().0;
    expect_rgb(
        pixel(
            &target.render(&context, &mut gpu, &pipelines).unwrap(),
            32,
            32,
        ),
        [0.5, 0., 0.25],
    );
    gpu.set_instance_transform(
        handles[0],
        SceneTransform::from_uniform_scale([0, 0, 2_000], 1_000_000),
    )
    .unwrap();
    expect_rgb(
        pixel(
            &target.render(&context, &mut gpu, &pipelines).unwrap(),
            32,
            32,
        ),
        [0.25, 0., 0.5],
    );
    gpu.remove_instance(handles[1]).unwrap();
    expect_rgb(
        pixel(
            &target.render(&context, &mut gpu, &pipelines).unwrap(),
            32,
            32,
        ),
        [0., 0., 0.5],
    );
    gpu.add_instance(red, true).unwrap();
    expect_rgb(
        pixel(
            &target.render(&context, &mut gpu, &pipelines).unwrap(),
            32,
            32,
        ),
        [0.25, 0., 0.5],
    );
}

#[test]
fn a_point_light_reaches_blended_fragments() {
    use worldrunner_render_plan::{
        SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneTint,
    };
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let lamp = SceneLocalLight::new(SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters: [0, 0, 1_500],
        color: SceneTint::new([1_000_000, 0, 0]).unwrap(),
        intensity_micro: 3_000_000,
        range_millimeters: 1500,
        decay_micro: 1_000_000,
        specular_scale_micro: 0,
        layer_mask: 1,
    })
    .unwrap();
    let glass = blend([64, 64, 64, 255], 1_000, SceneBlendKind::Straight);
    let scene = fixture(&[glass], false);
    let view = view(overhead_pose(), TARGET);
    let dark = capture_scene(&context, &scene, &view).unwrap();
    let scene = scene
        .with_local_lights(SceneLocalLights::new(vec![lamp]).unwrap())
        .unwrap();
    let lit = capture_scene(&context, &scene, &view).unwrap();
    let a = pixel(&dark, 32, 32);
    let b = pixel(&lit, 32, 32);
    assert!(b[0] > a[0] + 40, "{a:?} -> {b:?}");
    assert_eq!(b[1..], a[1..]);
}
