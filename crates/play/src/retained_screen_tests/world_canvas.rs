//! Managed world-space UI through submitted camera lists, with a screen-only control.

use super::*;
use crate::shader_fixture::{SHADER_FILE, executable_shader};
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, fixed, named,
    placed::placed_blit_parameters,
    shader,
    shaders::{no_cull, variant},
    vector_member,
};

const WORLD: &str = "
struct Material { clip_rect: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) facing: f32,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>,
                   @location(2) color: vec4<f32>, @location(3) normal: vec3<f32>) -> VOut {
    var projected = draw.view_projection * draw.object_to_world * vec4<f32>(position, 1.0);
    projected.y = -projected.y;
    return VOut(projected, uv, position.xy, color, normal.z);
}
fn fs_color(in: VOut) -> vec4<f32> {
    if any(in.local < material.clip_rect.xy) || any(in.local > material.clip_rect.zw) { discard; }
    let texel = textureSampleLevel(image, image_sampler, in.uv, 0.0);
    if texel.a < 0.5 { discard; }
    return texel * in.color;
}
@fragment fn fs_canvas(in: VOut) -> @location(0) vec4<f32> {
    let color = fs_color(in);
    return vec4<f32>(color.rgb * max(-in.facing, 0.0), color.a);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> { return fs_color(in); }";

pub(super) fn canvas_shader(roles: &[&'static str]) -> SyntheticShader {
    let mut parameters = placed_blit_parameters("_MainTex");
    parameters.constant_buffers[0].members = vec![vector_member("_ClipRect", 0)];
    let passes: Vec<_> = roles
        .iter()
        .map(|role| {
            let entry = if role.starts_with("Canvas") && *role != "CanvasWriter" {
                "fs_canvas"
            } else {
                "fs_main"
            };
            let mut spec = variant(&[], WORLD, entry, parameters.clone());
            spec.channels.extend([[3, 2], [1, 3]]);
            PassSpec {
                tags: vec![("LIGHTMODE", *role)],
                variants: vec![spec],
            }
        })
        .collect();
    let mut canvas = no_cull(shader(&[], &passes));
    for (role, pass) in roles
        .iter()
        .zip(&mut canvas.shader.parsed.sub_shaders[0].passes)
    {
        let state = &mut pass.state;
        state.depth.write = fixed(if *role == "Opaque" { 1.0 } else { 0.0 });
        state.stencil.reference = fixed(7.0);
        match *role {
            "CanvasWriter" => {
                state.blend[0].color_mask = named(15.0, "_ColorMask");
                state.stencil.both.pass = fixed(2.0); // Replace
            }
            "CanvasTest" => state.stencil.both.compare = fixed(3.0), // Equal
            _ => {}
        }
    }
    canvas
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let shaders = [
        ("occluder", 2000, 1, canvas_shader(&["Opaque"])),
        (
            "label",
            3000,
            2,
            canvas_shader(&["CanvasLabel", "CanvasTest"]),
        ),
        ("writer", 3000, 1, canvas_shader(&["CanvasWriter"])),
    ];
    let (mut entries, mut assets, mut objects) = (Vec::new(), Vec::new(), Vec::new());
    for (i, (name, queue, pass_count, shader)) in shaders.into_iter().enumerate() {
        let path = format!("fixture/{name}");
        let path_id = 7110 + i64::try_from(i).unwrap();
        entries.push(serde_json::json!({"path": path, "class": "Material", "asset": 2 * i + 1}));
        assets.push(serde_json::json!({
            "type": "Shader", "name": format!("{path}-shader"), "render_queue": queue,
            "pass_count": pass_count, "pass_names": vec![""; pass_count], "subshader_count": 1,
            "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": path_id
        }));
        assets.push(serde_json::json!({
            "type": "Material", "name": path, "shader": 2 * i, "render_queue": queue,
            "keywords": [], "tags": [], "disabled_passes": [], "floats": [], "ints": [],
            "colors": [], "textures": []
        }));
        objects.push(executable_shader(path_id, &shader));
    }
    stage_fixture(
        "world-canvas.fixture",
        &serde_json::json!({"entries": entries, "assets": assets}),
        objects,
    )
}

#[test]
fn retained_world_canvas_draws_in_the_camera_stack() {
    let _turn = fixture_turn();
    let (stage, request) = fixture();
    let (viewer, mut driver, gpu) =
        start_prepared_fixture(request, stage.path(), &window(&[0, 1, 2]));
    run_frames(viewer, &mut driver, gpu);
    let captures = driver.script.finish().unwrap();
    let ui = driver.host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 1, "only the screen control quad");
    assert!(ui.draws.iter().all(|draw| draw.material.is_none()));
    let report = driver.gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.lists["drawing lists drawn"], 4);
    assert_eq!(report.lists["renderers kept by culling"], 6);
    assert_eq!(
        report.list_draws, 7,
        "four list draws and three opaque draws"
    );
    for (tag, draws) in [("CanvasLabel", 2), ("CanvasWriter", 1), ("CanvasTest", 1)] {
        assert_eq!(
            report.lists[&format!("planned draws with pass tag {tag}")],
            draws
        );
    }
    assert_pixels(&captures);
}

type PixelSample = (u64, u32, u32, [u8; 3], &'static str);

fn assert_pixels(captures: &[Capture]) {
    let failures: Vec<_> = pixel_samples()
        .into_iter()
        .filter_map(|(frame, x, y, expected, reason)| {
            sample_failure(captures, frame, x, y, expected, reason)
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn pixel_samples() -> Vec<PixelSample> {
    frame_zero_samples()
        .into_iter()
        .chain(frame_one_samples())
        .chain(frame_two_samples())
        .collect()
}

fn frame_zero_samples() -> [PixelSample; 5] {
    [
        (
            0,
            14,
            42,
            [255, 0, 0],
            "explicit yellow multiplied by magenta vertex colour",
        ),
        (0, 32, 48, [255, 255, 255], "closer opaque geometry"),
        (0, 6, 27, [0, 0, 255], "above the local clip rectangle"),
        (
            0,
            43,
            19,
            [0, 0, 255],
            "second triangle excluded by the camera layer mask",
        ),
        (0, 16, 24, [0, 255, 0], "separate screen canvas"),
    ]
}

fn frame_one_samples() -> [PixelSample; 4] {
    [
        (1, 14, 42, [255, 0, 0], "inside the writer's opaque texels"),
        (
            1,
            23,
            42,
            [0, 0, 255],
            "inside the writer geometry at a transparent texel",
        ),
        (
            1,
            2,
            42,
            [0, 0, 255],
            "writer has no colour output outside the triangle",
        ),
        (
            1,
            14,
            54,
            [0, 0, 255],
            "inside the triangle outside the stencil geometry",
        ),
    ]
}

fn frame_two_samples() -> [PixelSample; 2] {
    [
        (
            2,
            14,
            42,
            [255, 0, 255],
            "the instance samples its replacement Alpha8 texture after clearing the override",
        ),
        (
            2,
            34,
            42,
            [0, 0, 255],
            "the transparent side of the replacement atlas",
        ),
    ]
}

fn sample_failure(
    captures: &[Capture],
    frame: u64,
    x: u32,
    y: u32,
    expected: [u8; 3],
    reason: &str,
) -> Option<String> {
    let got = capture_of(captures, frame).rgb(x, y);
    (got != expected)
        .then(|| format!("frame {frame} ({x},{y}) {reason}: expected {expected:?}, got {got:?}"))
}
