use super::{FrameInput, FrameRenderer, PassPlan, attachment, attachment_resource};
use crate::{
    CameraPose, SceneView, Viewport, device::GpuContext, frame::FrameUniform,
    offscreen::OffscreenTarget,
};
use std::sync::Arc;
use worldrunner_render_plan::SceneCamera;
use worldrunner_render_plan::world_procedural::{
    WorldProceduralFrame, WorldProceduralMaterial, WorldProceduralVertex,
};
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, FrameError, PassDeclaration, PassSlot, ResourceRef, ToneMap,
};

const SIZE: u32 = 64;
const VIEWPORT: Viewport = Viewport {
    width: SIZE,
    height: SIZE,
};

fn orthographic_frame() -> FrameUniform {
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        VIEWPORT,
    )
    .unwrap();
    let mut uniform = FrameUniform::unlit(&view);
    uniform.view = glam::Mat4::IDENTITY;
    uniform.view_projection =
        glam::camera::rh::proj::directx::orthographic(-1., 1., -1., 1., 0., 2.);
    uniform
}

fn quad(x: f32, z: f32, color: [u8; 4]) -> [WorldProceduralVertex; 6] {
    [
        [-0.2, -0.5],
        [0.2, -0.5],
        [-0.2, 0.5],
        [0.2, 0.5],
        [0.2, -0.5],
        [-0.2, 0.5],
    ]
    .map(|[dx, y]| WorldProceduralVertex {
        position_m: [x + dx, y, z],
        srgb_rgba: color,
        uv: [0; 2],
    })
}

fn meshes() -> WorldProceduralFrame {
    use WorldProceduralMaterial::*;
    let mut frame = WorldProceduralFrame::default();
    let soft = AlphaSoftOcclusion {
        fade_distance_m: 0.5,
    };
    for (x, z, material, color) in [
        (-0.75, -0.8, soft, [128, 0, 0, 128]),
        (-0.25, -1.25, soft, [128, 0, 0, 128]),
        (0.25, -1.75, soft, [128, 0, 0, 128]),
        (0.75, -1.25, AlphaDepthTested, [128, 0, 0, 128]),
        (-0.75, -0.9, AlphaDepthTested, [0, 128, 0, 128]),
    ] {
        frame.submit(&quad(x, z, color), material).unwrap();
    }
    frame
}

fn opaque(renderer: &FrameRenderer) -> (PassDeclaration, [AttachmentView; 2]) {
    let targets = renderer.targets();
    let color =
        AttachmentView::new(ResourceRef::new("test color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("test depth"), targets.depth().texture()).unwrap();
    let color_id = attachment_resource("scene color", &color);
    let depth_id = renderer.scene_depth_resource(&depth);
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(renderer.color_attachment(color_id, &color));
    let mut depth_attachment = attachment(depth_id, &depth, true);
    depth_attachment.load = AttachmentLoad::ClearDepth(0.5);
    pass.depth = Some(depth_attachment);
    (
        pass,
        [
            color.with_resource(color_id).unwrap(),
            depth.with_resource(depth_id).unwrap(),
        ],
    )
}

fn render(meshes: Option<Arc<WorldProceduralFrame>>, samples: u32) -> Vec<[u8; 4]> {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let device = context.device();
    let mut renderer = FrameRenderer::hdr(
        &context,
        [SIZE; 2],
        OffscreenTarget::COLOR_FORMAT,
        samples,
        ToneMap::Clamp,
        None,
    )
    .unwrap();
    let mut output = OffscreenTarget::new(device, VIEWPORT).unwrap();
    renderer.set_world_procedural_frame(meshes);
    let (opaque, views) = opaque(&renderer);
    context
        .submission()
        .prepare(device, |encoder, _| {
            renderer.encode_frame(
                device,
                encoder,
                PassPlan {
                    passes: &[opaque],
                    views: &views,
                },
                None,
                &mut [],
                FrameInput {
                    uniform: orthographic_frame(),
                    shadow: None,
                },
            )?;
            renderer
                .encode_output(encoder, output.color_view())
                .unwrap();
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap();
    output
        .read_rgba8(&context)
        .unwrap()
        .pixels
        .chunks_exact(4)
        .map(|pixel| <[u8; 4]>::try_from(pixel).unwrap())
        .collect()
}

fn at(image: &[[u8; 4]], x: usize, y: usize) -> [u8; 4] {
    image[y * SIZE as usize + x]
}

#[test]
fn world_procedural_meshes_blend_in_order_and_fade_against_opaque_depth() {
    let pixels = render(Some(Arc::new(meshes())), 1);
    let blank = render(None, 1);
    let samples = [8, 24, 40, 56].map(|x| at(&pixels, x, SIZE as usize / 2));
    let empty = [8, 24, 40, 56].map(|x| at(&blank, x, SIZE as usize / 2));
    assert_ne!(samples, empty, "the submitted meshes must draw");
    // Preserve the harness's established channel ranges and scene assertions.
    assert!((63..=69).contains(&samples[0][0]), "{samples:?}");
    assert!((90..=95).contains(&samples[0][1]), "{samples:?}");
    assert!((63..=69).contains(&samples[1][0]), "{samples:?}");
    assert_eq!(
        samples[2..],
        empty[2..],
        "full occlusion and hard depth test"
    );
    assert_eq!(empty[0], empty[1]);
    assert_eq!(empty[0][..3], [0; 3], "empty submission removes the meshes");
}

#[path = "procedural_tests/pixels.rs"]
mod pixels;
