//! Camera descriptor widths and retained packets across feedback changes.

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId, ShaderId, TextureId};
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::frame::{Mesh, OffscreenFrame};
use worldrunner_render_program::unity::offscreen::{
    CameraDraws, FeedbackLoopDraws, OffscreenOperations,
};
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::{
    POSITION, albedo_parameters, no_cull, quad, variant,
};
use worldrunner_render_program::unity::synthetic::{PassSpec, shader};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};

use super::camera::{CAMERA, LEFT, TARGET, halves, material, renderer};
use super::rig::{CLEAR, Rig, image, source};

const COLORS: [[u8; 4]; 3] = [[240, 20, 10, 255], [10, 230, 20, 255], [20, 30, 220, 255]];
const REPLACEMENT_TINT: [f32; 4] = [0.5, 1.0, 1.0, 1.0];
const GROUPS: [[u16; 4]; 4] = [[0, 1, 2, 3], [0, 0, 0, 0], [0, 2, 0, 0], [0, 0, 0, 0]];
const QUEUES: [i32; 4] = [2000, 2001, 2002, 2003];

const ALBEDO_TYPES: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }";
const ALBEDO_BINDINGS_FOUR: &str = "
@group(0) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var<uniform> draw: Draw;
@group(2) @binding(2) var albedo: texture_2d<f32>;
@group(3) @binding(3) var albedo_sampler: sampler;";
const ALBEDO_BINDINGS_GAP: &str = "
@group(0) @binding(0) var<uniform> material: Material;
@group(2) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var albedo: texture_2d<f32>;
@group(0) @binding(3) var albedo_sampler: sampler;";
const ALBEDO_BINDINGS_ONE: &str = "
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var albedo: texture_2d<f32>;
@group(0) @binding(3) var albedo_sampler: sampler;";
const ALBEDO_SHADER_BODY: &str = "
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}";
const ALBEDO_FRAGMENT: &str = "
@fragment fn fs_shifted(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(albedo, albedo_sampler, in.uv + vec2<f32>(0.5, 0.0)) * material.tint;
}";
fn albedo_shader(groups: [u16; 4]) -> ProgramShader {
    let mut parameters = albedo_parameters();
    for binding in &mut parameters.bindings {
        binding.slot.set = groups[binding.slot.binding as usize];
        if let ResourceKind::Texture {
            sampler: Some(sampler),
            ..
        } = &mut binding.kind
        {
            sampler.set = groups[sampler.binding as usize];
        }
    }
    let bindings = match groups {
        [0, 1, 2, 3] => ALBEDO_BINDINGS_FOUR,
        [0, 2, 0, 0] => ALBEDO_BINDINGS_GAP,
        [0, 0, 0, 0] => ALBEDO_BINDINGS_ONE,
        _ => unreachable!("fixture uses only the declared descriptor widths"),
    };
    let wgsl = format!("{ALBEDO_TYPES}{bindings}{ALBEDO_SHADER_BODY}{ALBEDO_FRAGMENT}");
    let synthetic = no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(&[], &wgsl, "fs_shifted", parameters)],
        }],
    ));
    ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap()
}

fn literal_shader() -> ProgramShader {
    let wgsl = "
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_literal(in: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.0, 1.0, 1.0);
}";
    let synthetic = no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(
                &[],
                wgsl,
                "fs_literal",
                VariantParameters {
                    constant_buffers: Vec::new(),
                    bindings: Vec::new(),
                },
            )],
        }],
    ));
    ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap()
}

fn literal_quad(center: f32) -> Mesh {
    let mut mesh = quad(0.5);
    let position = mesh
        .channels
        .iter_mut()
        .find(|channel| channel.source == POSITION)
        .unwrap();
    for vertex in position.bytes.chunks_exact_mut(12) {
        let x = f32::from_le_bytes(vertex[0..4].try_into().unwrap());
        vertex[0..4].copy_from_slice(&(x * 0.25 + center).to_le_bytes());
    }
    mesh
}

fn frames(rig: &mut Rig) -> [OffscreenFrame; 3] {
    let mut original = halves(rig, 1 << LEFT);
    original.materials.clear();
    original.renderers.clear();
    original.cameras.get_mut(&CAMERA).unwrap().pass = PassSelector::Tag {
        key: "LightMode".to_owned(),
        values: vec!["Alpha".to_owned()],
    };
    for (index, center) in [-0.75, -0.25, 0.25, 0.75].into_iter().enumerate() {
        add_descriptor_draw(rig, &mut original, index, center);
    }
    let mut feedback = original.clone();
    feedback
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .texture = TARGET;
    let mut restored = original.clone();
    restored
        .materials
        .get_mut(&MaterialId(3))
        .unwrap()
        .properties
        .values
        .set("_Tint", PropertyValue::Vector(REPLACEMENT_TINT));
    [original, feedback, restored]
}

fn add_descriptor_draw(rig: &mut Rig, frame: &mut OffscreenFrame, index: usize, center: f32) {
    let id = index as u64 + 1;
    let shader_id = ShaderId(id);
    rig.state.add_shader(
        shader_id,
        if index == 3 {
            literal_shader()
        } else {
            albedo_shader(GROUPS[index])
        },
    );
    let mut item = material([1.0; 4], QUEUES[index]);
    item.shader = Some(shader_id);
    if index < COLORS.len() {
        let texture = TextureId(100 + id);
        rig.state
            .set_texture(
                &mut rig.runtime,
                &source(texture.0, [1, 1], COLORS[index].to_vec()),
            )
            .unwrap();
        item.properties.textures.insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture,
                sampler: None,
            },
        );
    }
    let mut draw = renderer(id, LEFT, [0.25, 1.0, center, 0.0]);
    if index == 3 {
        let mesh = MeshId(20);
        rig.state
            .set_mesh(&mut rig.runtime, mesh, &literal_quad(center))
            .unwrap();
        draw.mesh = mesh;
    }
    frame.materials.insert(MaterialId(id), item);
    frame.renderers.insert(RendererId(id), draw);
}

fn reports(operations: &OffscreenOperations, refused: bool) {
    assert_eq!(
        operations.camera_draws(),
        vec![CameraDraws {
            camera: CAMERA,
            target: TARGET,
            drawn: if refused { 3 } else { 4 },
            unmatched: 0,
            missing_texture: 0,
            missing_channel: 0,
            feedback_loop: usize::from(refused),
        }]
    );
    assert_eq!(
        operations.feedback_loop_draws(),
        if refused {
            vec![FeedbackLoopDraws {
                texture: TARGET,
                draws: 1,
            }]
        } else {
            Vec::new()
        }
    );
}

fn submit(
    rig: &Rig,
    mut operations: OffscreenOperations,
    refused: bool,
    tint_changed: bool,
) -> Vec<u8> {
    reports(&operations, refused);
    let pending = operations.read_back(TARGET, 0, 0).unwrap();
    let encoder = rig.gpu.authority.begin(&rig.gpu.device).unwrap();
    operations
        .admit(&encoder)
        .unwrap()
        .prepare_authored(encoder)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    let bytes = pending.bytes(&rig.gpu.device);
    let stripe = if tint_changed {
        [10, 30, 220, 255]
    } else {
        COLORS[2]
    };
    let expected = image([8, 8], |x, _| match x / 2 {
        0 => COLORS[0],
        1 => {
            if refused {
                CLEAR
            } else {
                COLORS[1]
            }
        }
        2 => stripe,
        _ => [255, 0, 255, 255],
    });
    assert_eq!(bytes, expected);
    bytes
}

fn assert_reused(rig: &mut Rig, frame: &OffscreenFrame) {
    let before = rig.runtime.stats();
    let packet = rig.build(frame).unwrap();
    let after = rig.runtime.stats();
    assert_eq!(after.offscreen_draw_hits - before.offscreen_draw_hits, 4);
    assert_eq!(after.offscreen_group_hits - before.offscreen_group_hits, 8);
    assert_eq!(rig.finish_builds(before), (0, 0));
    drop(packet);
}

#[test]
fn mixed_descriptor_widths_reuse_groups_and_feedback_restores_changed_tint() {
    let mut rig = Rig::new();
    let [original, feedback, restored] = frames(&mut rig);
    let cold = rig.build(&original).unwrap();
    submit(&rig, cold, false, false);
    assert_reused(&mut rig, &original);
    let warm = rig.build(&original).unwrap();
    submit(&rig, warm, false, false);
    let first_feedback = rig.build(&feedback).unwrap();
    submit(&rig, first_feedback, true, false);
    let before_feedback = rig.runtime.stats();
    let repeat_feedback = rig.build(&feedback).unwrap();
    let after_feedback = rig.runtime.stats();
    assert_eq!(
        after_feedback.offscreen_draw_hits - before_feedback.offscreen_draw_hits,
        3
    );
    assert_eq!(
        after_feedback.offscreen_group_hits - before_feedback.offscreen_group_hits,
        7
    );
    assert_eq!(rig.finish_builds(before_feedback), (0, 0));
    submit(&rig, repeat_feedback, true, false);
    let changed = rig.build(&restored).unwrap();
    submit(&rig, changed, false, true);
    assert_reused(&mut rig, &restored);
    let restored_again = rig.build(&restored).unwrap();
    submit(&rig, restored_again, false, true);
}

#[test]
fn held_camera_packets_keep_frame_data_when_submitted_in_reverse_order() {
    let mut control = Rig::new();
    let [original, feedback, restored] = frames(&mut control);
    let original_packet = control.build(&original).unwrap();
    let original_pixels = submit(&control, original_packet, false, false);
    let feedback_packet = control.build(&feedback).unwrap();
    let feedback_pixels = submit(&control, feedback_packet, true, false);
    let restored_packet = control.build(&restored).unwrap();
    let restored_pixels = submit(&control, restored_packet, false, true);
    assert_ne!(original_pixels, restored_pixels);

    let mut held = Rig::new();
    let [original, feedback, restored] = frames(&mut held);
    let original_packet = held.build(&original).unwrap();
    let feedback_packet = held.build(&feedback).unwrap();
    let restored_packet = held.build(&restored).unwrap();
    let actual = [
        submit(&held, restored_packet, false, true),
        submit(&held, feedback_packet, true, false),
        submit(&held, original_packet, false, false),
    ];
    assert_eq!(actual, [restored_pixels, feedback_pixels, original_pixels]);
}
