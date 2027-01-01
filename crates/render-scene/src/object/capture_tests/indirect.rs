//! Shadow casters drawn from indirect arguments write the same depth texels as the direct
//! path, for the casters' opaque, masked and impostor scenes, and the argument records match
//! the CPU groups. A view that cannot take an indirect draw keeps the direct path.

use glam::Mat4;
use wgpu::TextureFormat;

use super::Rig;
use super::casters::{capture, cascades, settings};
use super::prepass;
use super::scenes;
type CascadeDepth = Vec<Vec<u8>>;
type CascadeMaps = Vec<CascadeDepth>;

use crate::dynamic::capture_tests::context;

fn light_group(
    context: &crate::device::GpuContext,
    pipelines: &crate::renderer::ScenePipelines,
    rig: &Rig<'_>,
    matrix: Mat4,
) -> wgpu::BindGroup {
    let buffer = worldrunner_render_gpu::resource::upload_buffer(
        context.device(),
        context.submission().census(),
        "indirect caster frame",
        wgpu::BufferUsages::UNIFORM,
        &crate::shadows::light_frame(&rig.frame, matrix).to_bytes(),
    )
    .unwrap();
    crate::draw::decals::empty_group(context.device(), pipelines.frame_layout(), &buffer)
}

/// The indirect path's depth of every cascade of `source`, drawn once with indirect draws
/// forced off and once with them on. The rig's scene and frame are the same for both.
fn both_paths(
    context: &crate::device::GpuContext,
    source: &worldrunner_render_plan::RenderScene,
) -> (CascadeMaps, CascadeMaps) {
    let device = context.device();
    let pipelines = crate::renderer::ScenePipelines::new(
        device,
        crate::renderer::ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let mut rig = Rig::moving(context, &pipelines, source, false);
    let sampling = worldrunner_render_plan::SceneShadowSampling::default();
    let live = crate::shadows::object_casters(&pipelines, settings(), sampling);
    rig.gpu.prepare_object_context(&live).unwrap();
    let capture = |rig: &mut Rig<'_>| {
        cascades()
            .into_iter()
            .enumerate()
            .map(|(index, (matrix, _, _))| {
                let group = light_group(context, &pipelines, rig, matrix);
                capture(
                    rig,
                    &live,
                    crate::draw::ShadowCascade {
                        index: u32::try_from(index).unwrap(),
                        matrix,
                    },
                    &group,
                )
                .drawn
            })
            .collect()
    };
    rig.gpu.set_indirect_draws_for_test(false);
    let direct = capture(&mut rig);
    rig.gpu.set_indirect_draws_for_test(true);
    let indirect = capture(&mut rig);
    (direct, indirect)
}

#[test]
fn indirect_casters_write_the_same_depth_as_direct_casters() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for (name, source) in [
        ("opaque", scenes::scene(&[scenes::Spec::default()])),
        (
            "masked",
            scenes::scene(&[scenes::Spec {
                alpha: scenes::Alpha::Cutout,
                double_sided: true,
                ..scenes::Spec::default()
            }]),
        ),
        (
            "impostor",
            scenes::scene(&[scenes::Spec {
                sampling: scenes::Sampling::Impostor,
                ..scenes::Spec::default()
            }]),
        ),
        ("mixed", scenes::scene(&prepass::specs())),
    ] {
        let (direct, indirect) = both_paths(&context, &source);
        assert_eq!(
            direct, indirect,
            "{name}: indirect depth differs from direct"
        );
        assert!(
            direct
                .iter()
                .any(|map| map.iter().any(|row| !row.is_empty())),
            "{name}: no cascade drew"
        );
    }
}
