use super::gpu_math_tests::{configured_frame, evaluate_source};
use glam::{Mat4, Vec2, Vec3, Vec4};

fn plane_position(matrix: Mat4, pixel: Vec2, normal: Vec3, depth: f32) -> Vec3 {
    let ndc = Vec2::new(pixel.x / 64.0 - 1.0, 1.0 - pixel.y / 32.0);
    let inverse = matrix.inverse();
    let near = inverse.project_point3(ndc.extend(0.0));
    let far = inverse.project_point3(ndc.extend(1.0));
    let ray = far - near;
    near + ray * (normal.dot(Vec3::new(0.0, 0.0, -depth) - near) / normal.dot(ray))
}

fn expected(matrix: Mat4, pixel: Vec2, normal: Vec3, depth: f32) -> [f32; 4] {
    let left = Vec2::new((pixel.x / 2.0).floor() * 2.0 + 0.5, pixel.y);
    let top = Vec2::new(pixel.x, (pixel.y / 2.0).floor() * 2.0 + 0.5);
    let dx = plane_position(matrix, left + Vec2::X, normal, depth)
        - plane_position(matrix, left, normal, depth);
    let dy = plane_position(matrix, top + Vec2::Y, normal, depth)
        - plane_position(matrix, top, normal, depth);
    [dx.x, dx.y, dy.x, dy.y]
}

#[test]
fn terrain_analytic_footprint_matches_pixel_pairs_on_flat_and_sloped_planes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context =
        crate::device::GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let mut frame = configured_frame(worldrunner_render_lighting::ExposureOwnership::SceneLinear(
        1.0,
    ));
    frame.raster_viewport = [128, 64];
    for matrix in [
        glam::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_2,
            2.0,
            0.1,
            1_000.0,
        ),
        glam::camera::rh::proj::directx::orthographic(-160.0, 160.0, -80.0, 80.0, 0.1, 1_000.0),
    ] {
        frame.view_projection = matrix;
        for normal in [
            Vec3::Z,
            Vec3::new(0.3, -0.5, 1.0).normalize(),
            Vec3::Z * 1e-7,
            Vec3::new(0.3, -0.5, 1.0) * 100.0,
        ] {
            for depth in [25.0, 250.0] {
                for pixel in [Vec2::new(40.5, 26.5), Vec2::new(41.5, 27.5)] {
                    check(&context, &frame, pixel, normal, depth);
                }
            }
        }
    }
}

fn check(
    context: &crate::device::GpuContext,
    frame: &crate::frame::FrameUniform,
    pixel: Vec2,
    normal: Vec3,
    depth: f32,
) {
    let position = plane_position(frame.view_projection, pixel, normal, depth);
    let clip = frame.view_projection * position.extend(1.0);
    let fragment = Vec4::new(pixel.x, pixel.y, clip.z / clip.w, 1.0 / clip.w);
    let entry = format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;\n\
         @compute @workgroup_size(1) fn evaluate_math() {{\n\
         let fragment = vec4<f32>({}, {}, {}, {});\n\
         let normal = vec3<f32>({}, {}, {});\n\
         result[0] = vec4<f32>(terrain_quad_footprint(fragment, vec2<f32>(1.0, 0.0), normal),\n\
         terrain_quad_footprint(fragment, vec2<f32>(0.0, 1.0), normal)); }}",
        fragment.x, fragment.y, fragment.z, fragment.w, normal.x, normal.y, normal.z,
    );
    let result = evaluate_source(context, super::TERRAIN_WGSL, &entry, Some(frame), None);
    for (actual, expected) in
        result
            .iter()
            .zip(expected(frame.view_projection, pixel, normal, depth))
    {
        assert!(
            (actual - expected).abs() < 2e-4,
            "{pixel:?} {normal:?} {depth}: {actual} != {expected}"
        );
    }
}

#[test]
fn terrain_receiver_displacement_matches_three_dimensional_plane_intersections() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context =
        crate::device::GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let mut frame = configured_frame(worldrunner_render_lighting::ExposureOwnership::SceneLinear(
        1.0,
    ));
    frame.raster_viewport = [128, 64];
    let crate::shader::ForwardSourceSet {
        terrain: source, ..
    } = crate::scene_metadata::receiver::producer_sources(
        crate::scene_metadata::MetadataOutput::Normal,
        crate::scene_metadata::receiver::ReceiverLayout::Front,
        0.0,
        crate::scene_metadata::receiver::ReceiverCapture::Normal,
    );
    for projection in [
        glam::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_2,
            2.0,
            0.1,
            1_000.0,
        ),
        glam::camera::rh::proj::directx::orthographic(-160.0, 160.0, -80.0, 80.0, 0.1, 1_000.0),
    ] {
        frame.view_projection = projection;
        for normal in [Vec3::Z, Vec3::new(0.3, -0.5, 1.0)] {
            for pixel in [Vec2::new(40.5, 26.5), Vec2::new(41.5, 27.5)] {
                for axis in [Vec2::X, Vec2::Y] {
                    check_receiver(&context, &source, &frame, (pixel, axis, normal));
                }
            }
        }
    }
}

fn check_receiver(
    context: &crate::device::GpuContext,
    source: &str,
    frame: &crate::frame::FrameUniform,
    (pixel, axis, normal): (Vec2, Vec2, Vec3),
) {
    let position = plane_position(frame.view_projection, pixel, normal, 250.0);
    let clip = frame.view_projection * position.extend(1.0);
    let fragment = Vec4::new(pixel.x, pixel.y, clip.z / clip.w, clip.w.recip());
    let first = pixel - axis * (pixel.floor().dot(axis) % 2.0);
    let expected = plane_position(frame.view_projection, first + axis, normal, 250.0)
        - plane_position(frame.view_projection, first, normal, 250.0);
    let entry = format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;\n\
         @compute @workgroup_size(1) fn evaluate_math() {{\n\
         let fragment = vec4<f32>({}, {}, {}, {});\n\
         let normal = vec3<f32>({}, {}, {});\n\
         let axis = vec2<f32>({}, {});\n\
         result[0] = vec4<f32>(scene_receiver_displacement(fragment, axis, normal), 0.0); }}",
        fragment.x,
        fragment.y,
        fragment.z,
        fragment.w,
        normal.x,
        normal.y,
        normal.z,
        axis.x,
        axis.y,
    );
    let result = evaluate_source(context, source, &entry, Some(frame), None);
    for (actual, expected) in result.iter().take(3).zip(expected.to_array()) {
        assert!(
            (actual - expected).abs() < 2e-4,
            "{pixel:?} {axis:?} {normal:?}: {actual} != {expected}"
        );
    }
}
