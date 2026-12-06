use super::*;
use glam::Vec3;

const STRETCH: [[i64; 3]; 3] = [[2_000_000, 0, 0], [0, 1_000_000, 0], [0, 0, 3_000_000]];
const MIRROR: [[i64; 3]; 3] = [[-1_000_000, 0, 0], [0, 1_000_000, 0], [0, 0, 1_000_000]];

fn placed(source: &RenderScene, placement: SceneTransform, meshes: Vec<SceneMesh>) -> RenderScene {
    let object = source.geometry().objects()[0].with_transform(placement);
    source
        .with_resources(
            source.resources().clone(),
            SceneGeometry::new(meshes, vec![object]).unwrap(),
            source.effects().cloned(),
        )
        .unwrap()
}

fn offset_quad(x: i64, normal_micro: [i64; 3]) -> SceneMesh {
    let mesh = quad();
    let lod = &mesh.lods()[0];
    let mut vertices = lod.vertices().to_vec();
    for vertex in &mut vertices {
        vertex.position_millimeters[0] += x;
        vertex.normal_micro = normal_micro;
    }
    SceneMesh::new(vec![
        SceneMeshLod::new(0, vertices, lod.indices().to_vec(), None).unwrap(),
    ])
    .unwrap()
}

#[test]
fn affine_gpu_mirror_preserves_front_faces() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 1);
    let normal = [0, 0, MICRO];
    let expected = render(
        &context,
        &placed(&source, identity(), vec![offset_quad(700, normal)]),
    );
    let mirrored = SceneTransform::from_basis([0; 3], MIRROR);
    let actual = render(
        &context,
        &placed(&source, mirrored, vec![offset_quad(-700, normal)]),
    );
    let index = (32 * TARGET as usize + 45) * 4;
    assert!(expected[index] > 100, "reference must be covered");
    assert_eq!(&actual[index..index + 4], &expected[index..index + 4]);
    let back = CameraPose {
        eye_millimeters: [0, -2_000, -2_000],
        target_millimeters: [0; 3],
    };
    let back = render_from(
        &context,
        &placed(&source, mirrored, vec![offset_quad(-700, normal)]),
        back,
    );
    assert_ne!(&back[index..index + 4], &actual[index..index + 4]);
}

#[test]
fn affine_gpu_stretched_normals_follow_analytic_hemisphere_lighting() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 1);
    let stretch = SceneTransform::from_basis([0; 3], STRETCH);
    let source = placed(&source, stretch, vec![offset_quad(0, [MICRO, 0, MICRO])]);
    let frame = FrameUniform {
        sun_irradiance: Vec3::ZERO,
        ambient_sky: Vec3::splat(0.5),
        ambient_ground: Vec3::ZERO,
        ..frame_from(pose())
    };
    let pixels = render_frame(&context, &source, &frame);
    let index = (32 * TARGET as usize + 32) * 4;
    // A^-T turns (1,0,1) into (1/2,0,1/3), whose unit z is 2/sqrt(13).
    let linear = 0.25 * (1.0 + 2.0 / 13.0_f32.sqrt());
    let expected = 255.0 * (1.055 * linear.powf(1.0 / 2.4) - 0.055);
    assert!(
        (f32::from(pixels[index]) - expected).abs() <= 1.0,
        "actual={}, expected={expected}",
        pixels[index]
    );
}

#[test]
fn affine_relief_reports_an_explicit_error_for_non_uniform_scale() {
    let source = impostor::relief_scene();
    let stretch = SceneTransform::from_basis([0; 3], STRETCH);
    let source = placed(&source, stretch, source.geometry().meshes().to_vec());
    assert!(
        matches!(super::super::PreparedScene::new(&source), Err(DrawError::Frame(error)) if error.to_string().contains("relief requires a uniform"))
    );
}
