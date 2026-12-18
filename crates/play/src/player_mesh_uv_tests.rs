//! A stored mesh and texture drawn through the stock scene path show the image the way the
//! game's data lays it out: texture coordinate v = 0 is the bottom row of the image.

use worldrunner_disunity_runtime::{MeshRun, PlayerMesh, PlayerTexture, TextureDimension};
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, RenderScene, SceneAlphaMode, SceneCamera, SceneGeometry,
    SceneMaterial, SceneMaterialParts, SceneObject, SceneParts, SceneResources, SceneTransform,
    TextureHandle,
};
use worldrunner_render_scene::draw::{PreparedScene, SceneGpu};
use worldrunner_render_scene::frame::FrameUniform;
use worldrunner_render_scene::offscreen::OffscreenTarget;
use worldrunner_render_scene::renderer::{ScenePipelineOptions, ScenePipelines};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};

use crate::player_meshes::player_scene_mesh;
use crate::textures::{BlockPath, player_scene_texture};

const SIZE: u32 = 16;
const RGBA32: u32 = 4;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// A 1x2 texture whose first stored row, the bottom of the image, is red and whose top row is blue.
fn red_below_blue() -> PlayerTexture {
    PlayerTexture {
        format: RGBA32,
        width: 1,
        height: 2,
        mips: 1,
        linear: false,
        generation: 1,
        distance_spread: 0,
        depth: 0,
        dimension: TextureDimension::D2,
        graphics_format: 0,
        bytes: [RED, BLUE].concat(),
    }
}

/// A quad facing the camera in the X/Z plane whose v = 0 edge is its bottom edge.
fn upright_quad() -> PlayerMesh {
    let corners = [
        [-2., -2., 0., 0.],
        [2., -2., 1., 0.],
        [2., 2., 1., 1.],
        [-2., 2., 0., 1.],
    ];
    PlayerMesh {
        generation: 1,
        positions: corners.map(|[x, z, ..]| [x, 0., z]).to_vec(),
        normals: vec![[0., -1., 0.]; 4],
        uvs: corners.map(|[.., u, v]| [u, v]).to_vec(),
        colors: vec![],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![MeshRun {
            slot: 0,
            first_index: 0,
            index_count: 6,
        }],
        left_out: 0,
    }
}

fn scene(mesh: &PlayerMesh, texture: &PlayerTexture) -> RenderScene {
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap();
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![player_scene_texture(texture, BlockPath::Rgba8).unwrap()],
            vec![material],
        )
        .unwrap(),
        geometry: SceneGeometry::new(vec![player_scene_mesh(mesh).unwrap().mesh], vec![object])
            .unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

fn draw(scene: &RenderScene) -> Vec<u8> {
    let context = crate::gpu_device::test_gpu_context();
    let viewport = Viewport {
        width: SIZE,
        height: SIZE,
    };
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -5_000, 0],
            target_millimeters: [0; 3],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        viewport,
    )
    .unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = SceneGpu::upload(
        context.device(),
        context.submission(),
        PreparedScene::new(scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    gpu.set_frame(context.submission(), FrameUniform::unlit(&view));
    OffscreenTarget::new(context.device(), viewport)
        .unwrap()
        .render(&context, &mut gpu, &pipelines)
        .unwrap()
        .pixels
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let offset = 4 * (y * SIZE + x) as usize;
    pixels[offset..offset + 4].try_into().unwrap()
}

/// The channel a sampled pixel is mostly made of; filtering and tone mapping leave it off the
/// texel's exact bytes.
fn dominant(pixel: [u8; 4]) -> &'static str {
    match pixel[0].cmp(&pixel[2]) {
        std::cmp::Ordering::Greater => "red",
        std::cmp::Ordering::Less => "blue",
        std::cmp::Ordering::Equal => "neither",
    }
}

#[test]
fn texture_coordinate_zero_samples_the_bottom_row_of_the_image() {
    let pixels = draw(&scene(&upright_quad(), &red_below_blue()));
    let (upper, lower) = (pixel(&pixels, 8, 4), pixel(&pixels, 8, 12));
    assert_eq!(
        (dominant(upper), dominant(lower)),
        ("blue", "red"),
        "the quad's top edge shows the image's top row and its bottom edge the bottom row; \
         upper {upper:?}, lower {lower:?}"
    );
}

#[test]
fn the_fixture_camera_shows_scene_up_at_the_top_of_the_image() {
    let mut half = upright_quad();
    half.positions = half
        .positions
        .iter()
        .map(|[x, y, z]| [*x, *y, (z + 2.) / 2.])
        .collect();
    let pixels = draw(&scene(&half, &red_below_blue()));
    let (upper, lower) = (pixel(&pixels, 8, 4), pixel(&pixels, 8, 12));
    assert_eq!(
        (upper[3], upper[..3] == [0, 0, 0]),
        (255, false),
        "the quad spans scene z 0 to 2 and draws in the upper half"
    );
    assert_eq!(lower[..3], [0, 0, 0], "the lower half is empty background");
}
