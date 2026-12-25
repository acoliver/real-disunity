//! The sky's textures count in the census of the context that draws them.
use super::preparation::PreparationError;
use super::{ColorTarget, DomeTextures, Sky, Variant, render_tests, scene_tests};
use crate::compositor::{ColorDepth, FrameRenderer, PrefixScene};
use crate::draw::SceneGpu;
use crate::frame::FrameUniform;
use crate::frame_hold::{owned, while_in_flight};
use crate::renderer::{ScenePipelineOptions, ScenePipelines};
use crate::test_support::upload_scene;
use crate::{device::GpuContext, view::Viewport};
use worldrunner_render_gpu::census::{MemoryCensus, MemoryRefusal};
use worldrunner_render_gpu::submission::PrepareError;
use worldrunner_render_post::{AttachmentView, FrameError};

const VISIBILITY: &str = "celestial visibility";
const COLUMNS: &str = "unused atmospheric columns";

/// `Rgba16Float` colour and `Depth32Float` depth, one sample each.
const fn visibility_bytes([width, height]: [u64; 2]) -> u64 {
    width * height * (8 + 4)
}

struct Rig {
    context: GpuContext,
    pipelines: ScenePipelines,
    gpu: SceneGpu,
    frame: FrameUniform,
}

/// A resident scene with a celestial body and an atmosphere without scattering.
fn rig() -> Rig {
    let context = GpuContext::shared_for_test().unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let source = scene_tests::scene(0, false, false);
    let gpu = upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let frame = FrameUniform::new(&scene_tests::view(), source.effects()).unwrap();
    Rig {
        context,
        pipelines,
        gpu,
        frame,
    }
}

fn census(rig: &Rig) -> MemoryCensus {
    rig.context.submission().census().clone()
}

fn scheduler(rig: &Rig, [width, height]: [u32; 2]) -> FrameRenderer {
    crate::offscreen::scheduler::renderer_for_exposure(
        &rig.context,
        Viewport { width, height },
        1_000_000,
    )
    .unwrap()
}

/// Encodes and submits one frame of the scene through `renderer`.
fn draw(rig: &mut Rig, renderer: &mut FrameRenderer) -> Result<(), FrameError> {
    let (color, depth): (AttachmentView, AttachmentView) =
        crate::offscreen::scheduler::scene_attachments(renderer).unwrap();
    let device = rig.context.device().clone();
    let prepared = rig
        .context
        .submission()
        .prepare(&device, |encoder, _| {
            renderer.encoding().encode_scene(
                &device,
                encoder,
                PrefixScene {
                    gpu: &mut rig.gpu,
                    pipelines: &rig.pipelines,
                },
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                rig.frame,
            )
        })
        .map_err(|error| match error {
            PrepareError::Preparation(error) => error,
            other => panic!("frame was not begun: {other}"),
        })?;
    prepared.submit().unwrap().index().unwrap();
    Ok(())
}

#[test]
fn celestial_visibility_is_counted_while_the_scene_or_a_frame_holds_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = rig();
    let census = census(&rig);
    let mut renderer = scheduler(&rig, [9, 3]);
    draw(&mut rig, &mut renderer).unwrap();
    let (drawn, resized) = while_in_flight(&rig.context, || {
        let drawn = owned(&census, VISIBILITY);
        let replaced = rig
            .gpu
            .capture_celestial_textures(rig.context.device(), [17, 5]);
        (drawn, replaced.map(|_| owned(&census, VISIBILITY)))
    });
    assert_eq!(drawn, visibility_bytes([9, 3]), "the drawn targets");
    assert_eq!(
        resized.unwrap(),
        visibility_bytes([9, 3]) + visibility_bytes([17, 5]),
        "the replaced targets stay counted while their frame is in flight"
    );
    assert_eq!(owned(&census, VISIBILITY), visibility_bytes([17, 5]));
    drop(rig.gpu);
    assert_eq!(owned(&census, VISIBILITY), 0);
}

#[test]
fn celestial_visibility_without_room_is_refused_and_keeps_the_previous_targets() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = rig();
    let census = census(&rig);
    let mut small = scheduler(&rig, [9, 3]);
    draw(&mut rig, &mut small).unwrap();
    let mut large = scheduler(&rig, [17, 5]);
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = draw(&mut rig, &mut large);
    assert!(
        matches!(
            &refused,
            Err(FrameError::Memory(MemoryRefusal { owner, bytes, .. }))
                if owner == VISIBILITY && *bytes == 17 * 5 * 8
        ),
        "{refused:?}"
    );
    assert_eq!(owned(&census, VISIBILITY), visibility_bytes([9, 3]));
}

#[test]
fn unused_atmosphere_columns_are_counted_until_the_sky_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = rig();
    let census = census(&rig);
    assert_eq!(
        owned(&census, COLUMNS),
        3 * 8,
        "three 1x1 Rgba16Float layers"
    );
    drop(rig.gpu);
    assert_eq!(owned(&census, COLUMNS), 0);
}

#[test]
fn unused_atmosphere_columns_without_room_refuse_the_sky() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let device = context.device();
    let layout = crate::upload::frame_bind_group_layout(device);
    let white = crate::upload::placeholder_texture(device, context.submission()).unwrap();
    let white = white.create_view(&wgpu::TextureViewDescriptor::default());
    let census = context.submission().census().clone();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let refused = Sky::new(
        device,
        &layout,
        ColorTarget {
            format: wgpu::TextureFormat::Rgba16Float,
            samples: 1,
        },
        Variant::independent(false),
        &render_tests::settings(),
        None,
        DomeTextures {
            views: &[],
            white: &white,
            census: &census,
        },
    );
    assert!(
        matches!(
            &refused,
            Err(PreparationError::Memory(MemoryRefusal { owner, bytes: 24, .. }))
                if owner == COLUMNS
        ),
        "{refused:?}"
    );
}
