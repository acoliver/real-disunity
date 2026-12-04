//! `Graphics.CopyTexture`: whole-mip copies between elements of texture arrays.

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::{BoundResource, DispatchRequest, ProgramRuntime};
use worldrunner_render_program::unity::module::StageKind;
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};

use crate::common::{player_binding, same, slot, stage, words_to_bytes};
use worldrunner_render_program::unity::offscreen::frame::{
    OffscreenFrame, Record, RenderDimension,
};
use worldrunner_render_program::unity::offscreen::{OffscreenError, RENDER_FORMATS};

use super::rig::{BLUE, GREEN, RED, Rig, ZERO, image, pixel, source, texture};

const SOURCE: TextureId = TextureId(5);
const ARRAY: TextureId = TextureId(12);

fn copy(source: TextureId, target: TextureId, to: (u32, u32), from: (u32, u32)) -> Record {
    Record::CopyTexture {
        source,
        source_element: from.0,
        source_mip: from.1,
        target,
        target_element: to.0,
        target_mip: to.1,
    }
}

fn array(size: [u32; 2], layers: u32, mips: u32) -> OffscreenFrame {
    let mut spec = texture(12, size);
    spec.dimension = RenderDimension::D2Array(layers);
    spec.mips = mips;
    OffscreenFrame {
        render_textures: vec![spec],
        ..OffscreenFrame::default()
    }
}

fn rig_with_sources() -> Rig {
    let mut rig = Rig::new();
    let quadrants = image([4, 4], |x, y| match (x < 2, y < 2) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => [255, 255, 255, 255],
    });
    rig.state
        .set_texture(&mut rig.runtime, &source(5, [4, 4], quadrants))
        .unwrap();
    rig.state
        .set_texture(&mut rig.runtime, &source(6, [2, 2], vec![9; 16]))
        .unwrap();
    rig
}

#[test]
fn a_copy_fills_one_element_and_leaves_the_others_as_they_were() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 3, 1);
    frame.records = vec![copy(SOURCE, ARRAY, (2, 0), (0, 0))];
    let result = rig
        .run(&frame, &[(ARRAY, 0, 0), (ARRAY, 0, 1), (ARRAY, 0, 2)])
        .unwrap();
    assert!(result[0].chunks(4).all(|texel| texel == ZERO));
    assert!(result[1].chunks(4).all(|texel| texel == ZERO));
    assert_eq!(pixel(&result[2], 4, (0, 0)), RED);
    assert_eq!(pixel(&result[2], 4, (3, 0)), GREEN);
    assert_eq!(pixel(&result[2], 4, (0, 3)), BLUE);
    assert_eq!(pixel(&result[2], 4, (3, 3)), [255, 255, 255, 255]);
}

#[test]
fn a_copy_names_the_mip_it_reads_and_the_mip_it_writes() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 1, 2);
    // The 2x2 source goes to mip 1 of the 4x4 target, which is 2x2.
    frame.records = vec![copy(TextureId(6), ARRAY, (0, 1), (0, 0))];
    let result = rig.run(&frame, &[(ARRAY, 1, 0), (ARRAY, 0, 0)]).unwrap();
    assert!(result[0].iter().all(|byte| *byte == 9));
    assert!(result[1].chunks(4).all(|texel| texel == ZERO));
}

#[test]
fn copies_run_in_call_order_and_the_later_one_wins() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 2, 1);
    frame.records = vec![
        copy(SOURCE, ARRAY, (0, 0), (0, 0)),
        copy(ARRAY, ARRAY, (1, 0), (0, 0)),
    ];
    let result = rig.run(&frame, &[(ARRAY, 0, 1)]).unwrap();
    assert_eq!(pixel(&result[0], 4, (0, 0)), RED);
    assert_eq!(pixel(&result[0], 4, (3, 3)), [255, 255, 255, 255]);
}

#[test]
fn a_copy_between_sizes_that_differ_is_a_named_error() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 1, 1);
    frame.records = vec![copy(TextureId(6), ARRAY, (0, 0), (0, 0))];
    let error = rig.build(&frame).err().unwrap();
    assert!(
        matches!(&error, OffscreenError::CopyMismatch { reason, .. } if reason.contains("sizes")),
        "{error}"
    );
}

#[test]
fn a_copy_between_formats_that_differ_is_a_named_error() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 1, 1);
    frame.render_textures[0].graphics_format = 48;
    frame.records = vec![copy(SOURCE, ARRAY, (0, 0), (0, 0))];
    let error = rig.build(&frame).err().unwrap();
    assert!(
        matches!(&error, OffscreenError::CopyMismatch { reason, .. } if reason.contains("formats")),
        "{error}"
    );
}

#[test]
fn a_copy_to_an_element_or_mip_the_target_lacks_is_a_named_error() {
    let mut rig = rig_with_sources();
    for to in [(2, 0), (0, 1)] {
        let mut frame = array([4, 4], 2, 1);
        frame.records = vec![copy(SOURCE, ARRAY, to, (0, 0))];
        let error = rig.build(&frame).err().unwrap();
        assert!(
            matches!(&error, OffscreenError::NoSuchSubresource { texture, .. } if *texture == ARRAY),
            "{to:?}: {error}"
        );
    }
}

#[test]
fn a_format_outside_the_table_is_a_named_error_with_its_code() {
    // 50 is R32G32_SFloat, which no offscreen test draws into.
    const OUTSIDE: u32 = 50;
    let mut rig = rig_with_sources();
    assert!(!RENDER_FORMATS.contains(&OUTSIDE));
    let mut frame = array([4, 4], 1, 1);
    frame.render_textures[0].graphics_format = OUTSIDE;
    let error = rig.build(&frame).err().unwrap();
    assert!(
        matches!(error, OffscreenError::UnsupportedFormat { code: OUTSIDE }),
        "{error}"
    );
}

#[test]
fn an_srgb_flag_that_disagrees_with_the_format_is_a_named_error() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 1, 1);
    frame.render_textures[0].srgb = true;
    let error = rig.build(&frame).err().unwrap();
    assert!(
        matches!(error, OffscreenError::SrgbMismatch { .. }),
        "{error}"
    );
}

#[test]
fn a_depth_that_is_not_16_24_or_32_bits_is_a_named_error() {
    let mut rig = rig_with_sources();
    let mut frame = array([4, 4], 1, 1);
    frame.render_textures[0].depth_bits = 8;
    let error = rig.build(&frame).err().unwrap();
    assert!(
        matches!(error, OffscreenError::UnsupportedDepth { bits: 8 }),
        "{error}"
    );
}

#[test]
fn authored_dispatch_reads_copied_and_untouched_array_layers() {
    let mut rig = rig_with_sources();
    rig.state
        .set_texture(&mut rig.runtime, &source(7, [4, 4], GREEN.repeat(16)))
        .unwrap();
    let mut frame = array([4, 4], 2, 1);
    // Seed layer zero in a preceding submission so only layer one advances in the next one.
    frame.records = vec![copy(TextureId(7), ARRAY, (0, 0), (0, 0))];
    rig.run(&frame, &[]).unwrap();
    frame.records = vec![copy(SOURCE, ARRAY, (1, 0), (0, 0))];
    let program =
        ProgramRuntime::compute_program(&rig.runtime, &read_layers_kernel().neutral().unwrap())
            .unwrap();
    let output = rig.runtime.create_buffer("layer colors", &[0; 32]).unwrap();
    let input = rig.state.texture_handle(ARRAY).unwrap();
    let mut work = rig.build(&frame).unwrap();
    work.dispatch(
        &mut rig.runtime,
        DispatchRequest {
            program: &program,
            bindings: &[
                BoundResource::texture(0, 0, input),
                BoundResource::buffer(0, 1, output),
            ],
            groups: [1, 1, 1],
        },
        0,
    )
    .expect("dispatch must sample layers with different versions after a copy");
    let read = work.read_runtime_buffer(&rig.runtime, output, 0).unwrap();
    let encoder = rig.gpu.authority.begin(&rig.gpu.device).unwrap();
    let submission = work
        .admit(&encoder)
        .unwrap()
        .prepare_authored(encoder)
        .unwrap()
        .submit()
        .unwrap();
    let expected = GREEN
        .into_iter()
        .chain(RED)
        .map(u32::from)
        .collect::<Vec<_>>();
    assert_eq!(read.resolve(submission).unwrap(), words_to_bytes(&expected));
}

fn read_layers_kernel() -> worldrunner_render_program::unity::module::StageProgram {
    stage(
        "@group(0) @binding(0) var layers: texture_2d_array<f32>;
         @group(0) @binding(1) var<storage, read_write> colors: array<vec4<u32>>;
         @compute @workgroup_size(2) fn main(@builtin(local_invocation_index) i: u32) {
             colors[i] = vec4<u32>(255. * textureLoad(layers, vec2<i32>(0), i32(i), 0));
         }",
        ("main", StageKind::Compute),
        vec![same(0, 0), same(0, 1)],
        VariantParameters {
            constant_buffers: vec![],
            bindings: vec![
                player_binding(
                    "layers",
                    slot(0, 0, 0),
                    ResourceKind::Texture {
                        sampler: None,
                        dimension: 10,
                    },
                ),
                player_binding("colors", slot(0, 1, 0), ResourceKind::Buffer),
            ],
        },
    )
}
