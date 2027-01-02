use super::*;
use crate::shader_fixture::{SHADER_FILE, executable_shader, write_objects};
use worldrunner_render_program::unity::synthetic::shaders::{POSITION_AND_UV, no_cull, variant};
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, binding, constant_buffer, fixed, matrix_member, shader,
};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};

const SKY_ID: i64 = 8101;
const NEAR_ID: i64 = 8102;
const SKY_WGSL: &str = "
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    return VOut(clip);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> { return vec4<f32>(0.0, 0.0, 1.0, 1.0); }";
const RED_WGSL: &str = "
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    return VOut(clip);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }";

fn authored_shader(source: &str, depth_write: bool) -> SyntheticShader {
    let parameters = VariantParameters {
        constant_buffers: vec![constant_buffer(
            "Draw",
            128,
            vec![
                matrix_member("unity_ObjectToWorld", 0),
                matrix_member("unity_MatrixVP", 64),
            ],
        )],
        bindings: vec![binding(
            "Draw",
            worldrunner_render_program::unity::synthetic::slot(
                0,
                0,
                worldrunner_render_program::unity::synthetic::VERTEX,
            ),
            ResourceKind::ConstantBuffer,
        )],
    };
    let mut pass = variant(&[], source, "fs_main", parameters);
    pass.channels = POSITION_AND_UV.to_vec();
    let mut result = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![pass],
        }],
    ));
    let depth = &mut result.shader.parsed.sub_shaders[0].passes[0].state.depth;
    depth.test = fixed(4.0);
    depth.write = fixed(if depth_write { 1.0 } else { 0.0 });
    result
}

fn fixture(directory: &Path) -> std::path::PathBuf {
    let sky = authored_shader(SKY_WGSL, false);
    let near = authored_shader(RED_WGSL, true);
    write_objects(
        directory,
        SHADER_FILE,
        vec![
            executable_shader(SKY_ID, &sky),
            executable_shader(NEAR_ID, &near),
        ],
    );
    let plan = serde_json::json!({
        "scene": "authored-sky", "sprites": [], "textures": [], "fonts": [], "axes": [], "differences": [], "objects": [],
        "assets": [
            {"type":"Shader", "name":"fixture/sky-shader", "render_queue":2000, "pass_count":1,
             "pass_names":[""], "subshader_count":1, "tags":[], "fallback":"", "file":SHADER_FILE, "path_id":SKY_ID},
            {"type":"Material", "name":"Fixture Sky", "shader":0, "render_queue":2000, "keywords":[], "tags":[], "disabled_passes":[], "floats":[], "ints":[], "colors":[], "textures":[]},
            {"type":"Shader", "name":"fixture/near-shader", "render_queue":2000, "pass_count":1,
             "pass_names":[""], "subshader_count":1, "tags":[], "fallback":"", "file":SHADER_FILE, "path_id":NEAR_ID},
            {"type":"Material", "name":"fixture/near", "shader":2, "render_queue":2000, "keywords":[], "tags":[], "disabled_passes":[], "floats":[], "ints":[], "colors":[], "textures":[]}
        ],
        "environment": {"ambient_mode":0,"ambient_sky":[0,0,0,1],"ambient_equator":[0,0,0,1],"ambient_ground":[0,0,0,1],
          "ambient_intensity":1,"ambient_probe":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
          "reflection_mode":0,"reflection_intensity":1,"custom_reflection":null,"skybox_reflection":null,"reflection_bounces":1,"reflection_resolution":128,
          "fog_enabled":false,"fog_color":[0,0,0,1],"fog_mode":0,"fog_density":0,"fog_start":0,"fog_end":1000,
          "subtractive_shadow_color":[0,0,0,1],"halo_strength":0,"flare_strength":0,"flare_fade_speed":0,"sun":null,"skybox_material":1}
    });
    let plan_path = directory.join("authored-sky.plan.json");
    std::fs::write(&plan_path, plan.to_string()).unwrap();
    let resources = serde_json::json!({
        "entries": [{"path":"fixture/near","class":"Material","asset":1}],
        "assets": [
            {"type":"Shader","name":"fixture/resource-near-shader","render_queue":2000,"pass_count":1,
             "pass_names":[""],"subshader_count":1,"tags":[],"fallback":"","file":SHADER_FILE,"path_id":NEAR_ID},
            {"type":"Material","name":"fixture/near","shader":0,"render_queue":2000,"keywords":[],"tags":[],"disabled_passes":[],
             "floats":[],"ints":[],"colors":[],"textures":[]}
        ]
    });
    std::fs::write(directory.join("resources.json"), resources.to_string()).unwrap();
    let request = directory.join("authored-sky.fixture");
    std::fs::write(&request, "portable-authored-sky-v1\n").unwrap();
    request
}

#[test]
fn scene_loaded_skybox_draws_through_both_gpu_entry_points_behind_nearer_geometry() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path());
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    host.run_slice(&request).unwrap();
    let report = gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.pixel_reads, 2);
}
