//! Synthetic DOTS stages sharing a batch window with per-stage array bounds.

use worldrunner_render_post::contracts::BufferUseKind;
use worldrunner_render_program::unity::offscreen::frame::{Instances, ListDraw, OffscreenFrame};
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::dots::{KEYWORD, METADATA, matrix};
use worldrunner_render_program::unity::synthetic::shaders::{no_cull, variant};
use worldrunner_render_program::unity::synthetic::{
    FRAGMENT, PassSpec, VERTEX, VariantSpec, binding, constant_buffer, fixed, shader, slot,
};
use worldrunner_unity_serialized::shader_parameters::{
    BufferMember, ResourceKind, VariantParameters,
};

use super::buffers::render;
use super::dots_instances::{Data, assert_cells, dots_frame, dots_item};
use super::rig::{BLUE, Rig};

const ENTRIES: usize = 1024;
const EDGE: usize = ENTRIES * 16;
const BLEND_WINDOW: &str = "UnityDOTSInstancing_MaterialPropertyMetadata";

const STAGES: &str = "
struct Words { to_world: i32, color: i32 }
@group(0) @binding(4) var<uniform> words: Words;
struct Raw { unity_DOTSInstanceDataRaw: array<vec4<f32>, ENTRIES> }
@group(0) @binding(5) var<storage, read> unity_DOTSInstanceData: Raw;
VERTEX_ARRAY
fn raw(word: u32) -> f32 {
    return VERTEX_VALUES[word / 4u][word % 4u];
}
fn column(at: u32) -> vec3<f32> {
    return vec3<f32>(raw(at), raw(at + 1u), raw(at + 2u));
}
@vertex fn vs_main(@location(0) p: vec3<f32>, @builtin(instance_index) i: u32)
    -> @builtin(position) vec4<f32> {
    let at = (u32(words.to_world) & 0x7fffffffu) / 4u + 12u * i;
    let moved = column(at) * p.x + column(at + 3u) * p.y + column(at + 6u) * p.z + column(at + 9u);
    return vec4<f32>(moved, 1.0);
}
@fragment fn fs_main() -> @location(0) vec4<f32> {
    let at = (u32(words.color) & 0x7fffffffu) / 16u;
    return unity_DOTSInstanceData.unity_DOTSInstanceDataRaw[at];
}";

fn member(property: &str, offset: i32) -> BufferMember {
    BufferMember {
        name: format!("unity_DOTSInstancingF4_Metadata{property}"),
        kind: 1,
        rows: 1,
        columns: 1,
        is_matrix: false,
        array_size: 0,
        offset,
    }
}

fn window_shader(entries: usize, kind: ResourceKind) -> ProgramShader {
    let wgsl = STAGES
        .replace("ENTRIES", &entries.to_string())
        .replace("VERTEX_ARRAY", "")
        .replace(
            "VERTEX_VALUES",
            "unity_DOTSInstanceData.unity_DOTSInstanceDataRaw",
        );
    window_shader_with_wgsl(entries, wgsl, kind)
}

fn window_shader_with_wgsl(entries: usize, mut wgsl: String, kind: ResourceKind) -> ProgramShader {
    let both = VERTEX | FRAGMENT;
    let mut parameters = VariantParameters {
        constant_buffers: vec![constant_buffer(
            BLEND_WINDOW,
            8,
            vec![member(METADATA, 0), member("_Color", 4)],
        )],
        bindings: vec![
            binding(BLEND_WINDOW, slot(0, 4, both), ResourceKind::ConstantBuffer),
            binding("unity_DOTSInstanceData", slot(0, 5, both), kind),
        ],
    };
    if kind == ResourceKind::ConstantBuffer {
        wgsl = wgsl.replace("var<storage, read>", "var<uniform>");
        let mut raw = member("unused", 0);
        "unity_DOTSInstanceDataRaw".clone_into(&mut raw.name);
        raw.kind = 0;
        raw.columns = 4;
        raw.array_size = i32::try_from(entries).unwrap();
        parameters.constant_buffers.push(constant_buffer(
            "unity_DOTSInstanceData",
            raw.array_size * 16,
            vec![raw],
        ));
    }
    let synthetic = shader(
        &[KEYWORD],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![VariantSpec {
                channels: vec![[0, 0]],
                ..variant(&[KEYWORD], &wgsl, "fs_main", parameters)
            }],
        }],
    );
    let mut synthetic = no_cull(synthetic);
    let blend = &mut synthetic.shader.parsed.sub_shaders[0].passes[0].state.blend[0];
    blend.dst = fixed(10.0);
    blend.dst_alpha = fixed(10.0);
    ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap()
}

// Each entry point sees its own declaration at the same binding.
fn mixed_shader(vertex_entries: Option<usize>, fragment_entries: usize) -> ProgramShader {
    let vertex = match vertex_entries {
        Some(count) => format!("array<vec4<f32>, {count}>"),
        None => "array<vec4<f32>>".to_owned(),
    };
    let wgsl = STAGES
        .replace("ENTRIES", &fragment_entries.to_string())
        .replace(
            "VERTEX_ARRAY",
            &format!("@group(0) @binding(5) var<storage, read> vertex_data: {vertex};"),
        )
        .replace("VERTEX_VALUES", "vertex_data");
    window_shader_with_wgsl(fragment_entries, wgsl, ResourceKind::Buffer)
}

fn upload(rig: &mut Rig, start: usize, writes: &[(usize, &[f32])]) -> Data {
    let mut bytes = vec![0; start + EDGE + 64];
    for &(at, values) in writes {
        let at = start + at;
        for (dst, value) in bytes[at..].chunks_exact_mut(4).zip(values) {
            dst.copy_from_slice(&value.to_le_bytes());
        }
    }
    Data {
        buffer: rig
            .runtime
            .create_buffer("DOTS window fixture", &bytes)
            .unwrap(),
        window: start as u64..bytes.len() as u64,
    }
}

fn batch(data: &Data, transform: u32, color: u32, visible: Vec<u32>) -> ListDraw {
    let mut item = dots_item(data, visible);
    let Instances::Dots(batch) = &mut item.instances else {
        unreachable!()
    };
    batch.metadata = vec![
        (METADATA.to_owned(), 0x8000_0000 | transform),
        ("_Color".to_owned(), 0x8000_0000 | color),
    ]
    .into();
    item
}

#[test]
fn dots_window_masks_fragment_color_past_the_last_entry() {
    let mut rig = Rig::new();
    let blue = [0.0, 0.0, 1.0, 1.0];
    let data = upload(
        &mut rig,
        256,
        &[
            (16, &matrix(0, 2)),
            (64, &matrix(1, 2)),
            (EDGE - 16, &blue),
            (EDGE, &blue),
        ],
    );
    let items = vec![
        batch(&data, 16, u32::try_from(EDGE - 16).unwrap(), vec![0]),
        batch(&data, 64, u32::try_from(EDGE).unwrap(), vec![0]),
    ];
    let frame = dots_frame(
        &mut rig,
        window_shader(ENTRIES, ResourceKind::Buffer),
        2,
        items,
    );
    assert_cells(&render(&mut rig, &frame), &[Some(BLUE), None]);
}

#[test]
fn dots_window_masks_vertex_matrix_past_the_last_entry() {
    let mut rig = Rig::new();
    let data = upload(
        &mut rig,
        0,
        &[
            (16, &[0.0, 0.0, 1.0, 1.0]),
            (EDGE - 48, &matrix(0, 2)),
            (EDGE, &matrix(1, 2)),
        ],
    );
    let items = vec![batch(
        &data,
        u32::try_from(EDGE - 48).unwrap(),
        16,
        vec![0, 1],
    )];
    let frame = dots_frame(
        &mut rig,
        window_shader(ENTRIES, ResourceKind::Buffer),
        2,
        items,
    );
    assert_cells(&render(&mut rig, &frame), &[Some(BLUE), None]);
}

fn storage_ranges(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<std::ops::Range<u64>> {
    let operations = rig.build(frame).unwrap();
    operations
        .operations()
        .iter()
        .flat_map(|op| op.buffers.iter())
        .filter(|use_| use_.kind == BufferUseKind::Storage)
        .map(|use_| use_.view.range())
        .collect()
}

#[test]
fn dots_window_size_comes_from_the_declared_array() {
    let mut rig = Rig::new();
    let data = upload(&mut rig, 256, &[(16, &matrix(0, 1))]);
    let items = vec![batch(&data, 16, 64, vec![0])];
    let frame = dots_frame(&mut rig, window_shader(64, ResourceKind::Buffer), 1, items);
    let views = storage_ranges(&mut rig, &frame);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0], 256..1280);
}

#[test]
fn dots_window_reads_the_batch_when_the_shader_declares_a_uniform() {
    let mut rig = Rig::new();
    let data = upload(
        &mut rig,
        256,
        &[(16, &matrix(0, 1)), (64, &[0.0, 0.0, 1.0, 1.0])],
    );
    let items = vec![batch(&data, 16, 64, vec![0])];
    let frame = dots_frame(
        &mut rig,
        window_shader(64, ResourceKind::ConstantBuffer),
        1,
        items,
    );
    assert_cells(&render(&mut rig, &frame), &[Some(BLUE)]);
}

#[test]
fn cached_selection_checks_the_original_batch_range_before_binding_the_array() {
    use worldrunner_render_program::unity::offscreen::OffscreenError;
    use worldrunner_render_program::unity::offscreen::frame::Record;

    for (length, invalid, reason) in [
        (
            1024,
            256..1276,
            "holds 1020 bytes and the shader reads 1024",
        ),
        (
            16448,
            256..16708,
            "bytes 256..16708 of a buffer of 16704 bytes",
        ),
        (1024, 260..1284, "multiples of"),
    ] {
        let mut rig = Rig::new();
        let mut data = upload(&mut rig, 256, &[(16, &matrix(0, 1))]);
        data.window.end = data.window.start + length;
        let items = vec![batch(&data, 16, 64, vec![0])];
        let mut frame = dots_frame(&mut rig, window_shader(64, ResourceKind::Buffer), 1, items);
        rig.build(&frame).unwrap();
        let before = rig.runtime.stats();

        // Keep the same size class so the second draw has to revalidate a cached selection.
        let Record::Draws(list) = &mut frame.records[1] else {
            unreachable!()
        };
        let Instances::Dots(batch) = &mut std::sync::Arc::make_mut(list).draws[0].instances else {
            unreachable!()
        };
        batch.window = invalid;
        let error = rig.build(&frame).err().expect("invalid batch window");
        assert!(
            matches!(&error, OffscreenError::UnsupportedBuffer {name, set: 0, binding: 5, why}
            if name == "unity_DOTSInstanceData" && why.contains(reason)),
            "{error}"
        );
        assert_eq!(rig.runtime.stats().plans_reused - before.plans_reused, 1);
    }
}

#[test]
fn runtime_vertex_and_fixed_fragment_draw_share_binding_five() {
    let mut rig = Rig::new();
    let blue = [0.0, 0.0, 1.0, 1.0];
    // Separate allocations keep both reads visible when the pass merges buffer uses.
    let last = upload(&mut rig, 256, &[(144, &matrix(0, 2)), (112, &blue)]);
    let past = upload(&mut rig, 256, &[(192, &matrix(1, 2)), (128, &blue)]);
    let items = vec![
        batch(&last, 144, 112, vec![0]),
        batch(&past, 192, 128, vec![0]),
    ];
    let frame = dots_frame(&mut rig, mixed_shader(None, 8), 2, items);
    let ranges = storage_ranges(&mut rig, &frame);
    assert_eq!(ranges, [last.window, past.window]);
    assert_cells(&render(&mut rig, &frame), &[Some(BLUE), None]);
}

#[test]
fn fixed_vertex_and_larger_fragment_draw_track_the_maximum_array_span() {
    let mut rig = Rig::new();
    let blue = [0.0, 0.0, 1.0, 1.0];
    let data = upload(
        &mut rig,
        256,
        &[(16, &matrix(0, 2)), (64, &matrix(1, 2)), (192, &blue)],
    );
    let items = vec![batch(&data, 16, 192, vec![0, 1])];
    let frame = dots_frame(&mut rig, mixed_shader(Some(4), 16), 2, items);
    let ranges = storage_ranges(&mut rig, &frame);
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0], 256..512);
    assert_cells(&render(&mut rig, &frame), &[Some(BLUE), None]);
}

#[test]
fn mixed_stage_batch_shorter_than_the_larger_array_is_refused() {
    use worldrunner_render_program::unity::offscreen::OffscreenError;

    let mut rig = Rig::new();
    let mut data = upload(&mut rig, 256, &[(16, &matrix(0, 2)), (64, &matrix(1, 2))]);
    data.window.end = data.window.start + 255;
    let items = vec![batch(&data, 16, 192, vec![0, 1])];
    let frame = dots_frame(&mut rig, mixed_shader(Some(4), 16), 2, items);

    let error = rig
        .build(&frame)
        .err()
        .expect("undersized mixed-stage window");
    assert!(
        matches!(&error, OffscreenError::UnsupportedBuffer { name, set: 0, binding: 5, why }
            if name == "unity_DOTSInstanceData" && why.contains("holds 255 bytes and the shader reads 256")),
        "{error}"
    );
}
