//! A source-authored atlas pass that samples a stored image only inside its draw's clip.

use std::collections::{BTreeMap, BTreeSet};

use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureDimension, TextureSampler};
use worldrunner_render_program::layers::Layers;
use worldrunner_render_program::unity::constants::pack_variant_buffer;
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV;
use worldrunner_world_simulation::graphics::ShaderProperties;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiLayers, UiMaterial, UiPresentation,
};

use crate::offscreen::assets::{AssetError, Assets};

use super::super::{
    FRAGMENT, PassSpec, ResourceKind, SyntheticShader, VERTEX, VariantParameters, binding,
    constant_buffer, matrix_member, no_cull, shader, slot, synthetic_shader, variant,
    vector_member,
};
use super::{
    OffscreenWork, RED, SIDE, UiTexture, World, ZERO, flush_atlas, frame_snapshot, material, plan,
    quad, world,
};
use crate::offscreen::{ids, properties};
use crate::player_textures::FIRST_PLAYER_TEXTURE;

pub(super) const IMAGE: u64 = FIRST_PLAYER_TEXTURE;
const CLIP: &str = "_ClipRect";
const MAIN: &str = "_MainTex";

const WGSL: &str = "
struct Draw { view_projection: mat4x4<f32> }
struct Clip { rect: vec4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var<uniform> clip: Clip;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) pixel: vec2<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var projected = draw.view_projection * vec4<f32>(position, 1.0);
    projected.y = -projected.y;
    return VOut(projected, uv, position.xy);
}
@fragment fn fs_clip(in: VOut) -> @location(0) vec4<f32> {
    if any(in.pixel < clip.rect.xy) || any(in.pixel > clip.rect.zw) { discard; }
    return textureSampleLevel(image, image_sampler, in.uv, 0.0);
}";

pub(in super::super) fn sampling_pass() -> SyntheticShader {
    sample_image(WGSL, 4)
}

pub(in super::super) fn volume_sampling_pass() -> SyntheticShader {
    let source = WGSL.replace("texture_2d<f32>", "texture_3d<f32>").replace(
        "image_sampler, in.uv, 0.0",
        "image_sampler, vec3<f32>(in.uv, 0.25), 0.0",
    );
    sample_image(&source, 6)
}

fn sample_image(source: &str, dimension: i32) -> SyntheticShader {
    let params = VariantParameters {
        constant_buffers: vec![
            constant_buffer("Draw", 64, vec![matrix_member("unity_MatrixVP", 0)]),
            constant_buffer("Clip", 16, vec![vector_member(CLIP, 0)]),
        ],
        bindings: vec![
            binding("Draw", slot(0, 0, VERTEX), ResourceKind::ConstantBuffer),
            binding("Clip", slot(0, 1, FRAGMENT), ResourceKind::ConstantBuffer),
            binding(
                MAIN,
                slot(0, 2, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 3, FRAGMENT)),
                    dimension,
                },
            ),
            binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    };
    let mut spec = variant(&[], source, "fs_clip", params);
    spec.channels = POSITION_AND_UV.to_vec();
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![spec],
        }],
    ))
}

fn image_quad(material: UiMaterial, rect: [f32; 4]) -> UiDraw {
    let mut draw = quad(Some(material), Some(UiTexture::Image(IMAGE)), rect);
    for corner in &mut draw.corners {
        corner[2] = 100.;
    }
    draw
}

fn fixture(world: &mut World) -> (UiPresentation, UiLayers) {
    let shader = shader(world, "ui_clip");
    let id = world.create_material(shader).unwrap();
    let used = material(world, id);
    let mut clipped = image_quad(used, [2., 1., 6., 7.]);
    clipped.clip_rect = [3, 2, 3, 4];
    let mut without_image = clipped.clone();
    without_image.texture = None;
    plan(vec![
        image_quad(used, [1., 1., 2., 2.]),
        quad(None, None, [0., 0., 1., 1.]),
        image_quad(used, [2., 1., 6., 7.]),
        clipped,
        without_image,
    ])
}

#[test]
fn material_clip_rect_packs_viewport_values_with_or_without_a_span_image() {
    let mut world = world();
    let (plan, layers) = fixture(&mut world);
    assert_eq!(layers.runs[1].atlas, [2, 0, 6, 7]);
    assert_eq!(layers.runs[2].atlas, [0, 7, 3, 4]);
    let (frame, snapshot, host_work) = frame_snapshot(&mut world, &plan, &layers);
    assert_eq!(
        snapshot.work.len(),
        host_work,
        "atlas registration preserves host work"
    );
    let synthetic = sampling_pass();
    let mut shader = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
    let pass = shader.resolve(&PassSelector::Index(0), &[]).unwrap();
    let clip = clip_buffer(&pass.variant.parameters.constant_buffers);
    let available = BTreeSet::from([IMAGE]);
    let refused = BTreeMap::new();
    let mut textures = properties::Textures::new(&snapshot.render_textures, &available, &refused);
    let empty = ShaderProperties::default();
    let draws: Vec<_> = frame
        .work()
        .filter_map(|work| match work {
            OffscreenWork::DrawMesh { block, .. } => Some(block.as_deref().unwrap_or(&empty)),
            _ => None,
        })
        .collect();
    let viewport = [
        0.,
        0.,
        f32::from(u16::try_from(SIDE).unwrap()),
        f32::from(u16::try_from(SIDE).unwrap()),
    ];
    let clipped = [3., 2., 6., 6.];
    let expected = [
        (viewport, true),
        (viewport, true),
        (clipped, true),
        (clipped, false),
    ];
    assert_eq!(draws.len(), expected.len());
    let packed: Vec<_> = draws
        .into_iter()
        .zip(expected)
        .map(|(block, (_, has_image))| pack_clip_block(block, has_image, clip, &mut textures))
        .collect();
    assert_eq!(packed, expected.map(|(rect, _)| (rect, Vec::new())));
}

fn clip_buffer(
    buffers: &[worldrunner_unity_serialized::shader_parameters::ConstantBuffer],
) -> &worldrunner_unity_serialized::shader_parameters::ConstantBuffer {
    buffers.iter().find(|buffer| buffer.name == "Clip").unwrap()
}

fn pack_clip_block(
    block: &ShaderProperties,
    has_image: bool,
    clip: &worldrunner_unity_serialized::shader_parameters::ConstantBuffer,
    textures: &mut properties::Textures<'_>,
) -> ([f32; 4], Vec<String>) {
    let layer = properties::layer(block, textures);
    let sources = [&layer];
    let layers = Layers::new(&sources);
    assert_eq!(
        layers.texture(MAIN).map(|t| t.texture),
        if has_image {
            ids::stored_texture(IMAGE)
        } else {
            None
        }
    );
    let packed = pack_variant_buffer(clip, &layers.values(), 16).unwrap();
    let values = std::array::from_fn(|i| {
        f32::from_le_bytes(packed.bytes[4 * i..4 * i + 4].try_into().unwrap())
    });
    (values, packed.missing)
}

pub(super) struct SolidImage(pub(super) [u8; 4]);

impl Assets for SolidImage {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok((identity == IMAGE && known != 1).then(|| PlayerTexture {
            format: 4,
            width: 1,
            height: 1,
            mips: 1,
            linear: true,
            generation: 1,
            distance_spread: 0,
            depth: 0,
            dimension: TextureDimension::D2,
            graphics_format: 0,
            bytes: self.0.to_vec(),
        }))
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

#[test]
fn material_clip_rect_gates_coverage_in_original_vertex_space() {
    let mut world = world();
    let (plan, mut layers) = fixture(&mut world);
    // Widen the clipped run's raster bounds so the atlas viewport does not do the shader's job.
    let run = &mut layers.runs[2];
    run.spans.truncate(1);
    run.bounds = [2, 1, 6, 7];
    run.atlas = [0, 7, 6, 7];
    layers.atlas_size = [8, 14];
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let atlas = flush_atlas(&frame, snapshot, &SolidImage(RED));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    assert_eq!(atlas.at(2, 0), RED, "unclipped interior");
    assert_eq!(atlas.at(7, 6), RED, "unclipped viewport edge");
    assert!(atlas.is([1, 8, 3, 4], RED), "inside the clip");
    assert!(atlas.is([0, 7, 1, 7], ZERO), "left of the clip");
    assert!(atlas.is([4, 7, 2, 7], ZERO), "right of the clip");
    assert!(atlas.is([0, 7, 6, 1], ZERO), "below the clip");
    assert!(atlas.is([0, 12, 6, 2], ZERO), "above the clip");
}

mod stored_images {
    use super::*;
    use crate::offscreen::texture_of;
    use crate::player_textures::PlayerTextures;
    use crate::player_ui::{PlayerUi, Screen};
    use worldrunner_render_plan::simulation::SpriteTextures;
    use worldrunner_scene_viewer::RetainedUpdate;
    use worldrunner_world_simulation::ui::presentation::CanvasCamera;

    fn authored_image(shader_name: &str, camera_canvas: bool) -> (World, UiPresentation) {
        let mut world = world();
        let shader = shader(&mut world, shader_name);
        let id = world.create_material(shader).unwrap();
        super::super::set_ui_queue(&mut world, id);
        let mut draw = quad(
            Some(material(&world, id)),
            Some(UiTexture::Image(IMAGE)),
            [0., 0., 2., 2.],
        );
        if camera_canvas {
            let object = world
                .create_object(worldrunner_world_simulation::ObjectDesc::default())
                .unwrap();
            let camera = world
                .add_component(
                    object,
                    worldrunner_world_simulation::ComponentDesc::Camera(
                        worldrunner_world_simulation::presentation::Camera::default(),
                    ),
                )
                .unwrap();
            super::super::globals::draw_list(&mut world, camera, 1);
            draw.canvas_camera = Some(CanvasCamera {
                camera,
                layer: 0,
                world_per_pixel: 1.,
            });
        }
        let mut plan = UiPresentation {
            draws: vec![draw],
            ..Default::default()
        };
        plan.shaders
            .insert(material(&world, id), shader_name.to_owned());
        (world, plan)
    }

    fn without_sprite(stored: &PlayerTexture) -> (PlayerTextures, SpriteTextures) {
        let mut player = PlayerTextures::default();
        let mut sprites = SpriteTextures::default();
        player.convert(IMAGE, stored, None, &mut sprites);
        assert!(
            !sprites.textures.contains_key(&IMAGE),
            "fixture must lack a converted sprite"
        );
        (player, sprites)
    }

    fn viewport() -> Screen {
        Screen {
            size: [SIDE; 2],
            max_texture: super::super::LIMIT,
        }
    }

    fn assert_atlas_image(
        stored: PlayerTexture,
        shader: &str,
        camera_canvas: bool,
        expected: [u8; 4],
    ) {
        let (mut world, mut plan) = authored_image(shader, camera_canvas);
        let (player, sprites) = without_sprite(&stored);
        let mut ui = PlayerUi::default();
        let mut reports = Vec::new();
        let original = plan.clone();
        ui.prepare(&mut plan, viewport(), &sprites, &player, |line| {
            reports.push(line);
        })
        .expect("the offscreen uploader can read the authored image");
        let mut admitted = original.clone();
        admitted.shaders.clear(); // Admission consumes the shader names for its report.
        assert_eq!(
            plan, admitted,
            "prepare dropped the authored image: {reports:?}"
        );
        let Some(RetainedUpdate::Ui(overlay)) = ui
            .update(original, viewport(), &sprites, &player, |line| {
                reports.push(line);
            })
            .unwrap()
        else {
            panic!("the draw must update the retained overlay")
        };
        assert_eq!(
            overlay.quad_count(),
            1,
            "the atlas run is composited: {reports:?}"
        );
        assert!(reports.is_empty(), "{reports:?}");
        let frame = ui
            .frame()
            .expect("the authored image must have a draw in the atlas");
        let mut snapshot = super::super::snapshot(&mut world);
        snapshot.include_materials(
            &world,
            plan.draws
                .iter()
                .filter_map(|draw| draw.material)
                .map(|material| material.id),
        );
        let mut assets = super::super::stored([]);
        assets.textures.insert(IMAGE, stored);
        let atlas = flush_atlas(frame, snapshot, &assets);
        assert!(
            atlas.outcome.report.failures.is_empty(),
            "{:?}",
            atlas.outcome.report.examples
        );
        assert!(atlas.is([0, 0, 2, 2], expected));
    }

    fn bc6h() -> PlayerTexture {
        PlayerTexture {
            width: 4,
            height: 4,
            ..super::super::super::super::assets::texture(24, true, vec![0; 16])
        }
    }

    #[test]
    fn authored_image_overlay_draws_bc6h() {
        assert_atlas_image(bc6h(), "ui_clip", false, [0, 0, 0, 255]);
    }

    #[test]
    fn authored_image_overlay_draws_graphics_format_88_volume() {
        let volume = PlayerTexture {
            format: 0,
            graphics_format: 88,
            width: 1,
            height: 1,
            dimension: TextureDimension::D3,
            depth: 2,
            bytes: [RED, [0, 0, 255, 255]].concat(),
            ..bc6h()
        };
        assert_atlas_image(volume, "ui_volume", false, RED);
    }

    #[test]
    fn authored_image_camera_canvas_draws_bc6h() {
        assert_atlas_image(bc6h(), "ui_clip", true, [0, 0, 0, 255]);
    }

    #[test]
    fn authored_image_camera_canvas_refuses_an_unsupported_format_by_name() {
        let unsupported = PlayerTexture {
            format: 17,
            ..bc6h()
        };
        let (player, sprites) = without_sprite(&unsupported);
        let id = ids::stored_texture(IMAGE).unwrap();
        assert!(texture_of(id, &unsupported, None, true).is_err());
        let (_, mut plan) = authored_image("ui_clip", true);
        let draw = &plan.draws[0];
        let owner = draw.canvas_camera.unwrap();
        let material = draw.material.unwrap().id;
        let error = PlayerUi::default()
            .prepare(&mut plan, viewport(), &sprites, &player, |line| {
                panic!("{line}")
            })
            .expect_err("the visible camera draw needs its image");
        assert_eq!(
            error,
            format!(
                "missing UI image {IMAGE} for camera {:?}, canvas layer {}, material {material:?}: texture conversion failed: TextureFormat 17 textures are not drawn yet",
                owner.camera, owner.layer
            )
        );
    }
}
