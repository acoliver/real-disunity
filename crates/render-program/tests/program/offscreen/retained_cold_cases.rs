//! Compare ordered packet data across isolated changes to retained frame inputs.

use std::ops::Range;

use super::*;
use worldrunner_render_post::contracts::{
    AccessMode, BufferUse, BufferUseKind, ResourceUse, TextureRange, UseKind,
};
use worldrunner_render_program::sampler::{Filter, SamplerState, Wrap};
use worldrunner_render_program::unity::offscreen::frame::{Attachment, Attachments, Clear};

#[derive(Debug, PartialEq, Eq)]
enum Work {
    Upload(Vec<u8>),
    Draws(Vec<Vec<Option<wgpu::ColorWrites>>>),
    Raster,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Operation {
    id: RasterId,
    work: Work,
    textures: Vec<TextureAccess>,
    buffers: Vec<BufferAccess>,
}

#[derive(Debug, PartialEq, Eq)]
struct BufferAccess {
    kind: BufferUseKind,
    access: AccessMode,
    range: Range<u64>,
    version: u32,
    before: Option<u32>,
}

impl From<&BufferUse> for BufferAccess {
    fn from(usage: &BufferUse) -> Self {
        Self {
            kind: usage.kind,
            access: usage.access,
            range: usage.view.range(),
            version: usage.view.version(),
            before: usage.before,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TextureAccess {
    kind: UseKind,
    access: AccessMode,
    range: TextureRange,
    version: u32,
    before: Option<u32>,
}

impl From<&ResourceUse> for TextureAccess {
    fn from(usage: &ResourceUse) -> Self {
        Self {
            kind: usage.kind,
            access: usage.access,
            range: usage.view.range().clone(),
            version: usage.view.version(),
            before: usage.before,
        }
    }
}

fn signature(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Operation> {
    signature_of(&rig.build(frame).unwrap())
}

pub(super) fn signature_of(
    operations: &worldrunner_render_program::unity::offscreen::OffscreenOperations,
) -> Vec<Operation> {
    operations
        .operations()
        .iter()
        .map(|operation| {
            let (work, reads) = match &operation.work {
                TypedWork::Upload { bytes, .. } => (Work::Upload(bytes.clone()), &[][..]),
                TypedWork::Draws { pass, draws } => (
                    Work::Draws(
                        draws
                            .iter()
                            .map(|draw| draw.color_write_masks().collect())
                            .collect(),
                    ),
                    pass.uses.as_slice(),
                ),
                TypedWork::Raster(pass) => (Work::Raster, pass.uses.as_slice()),
                work => panic!("unexpected operation: {work:?}"),
            };
            Operation {
                id: operation.id,
                work,
                textures: operation
                    .textures
                    .iter()
                    .chain(reads)
                    .map(TextureAccess::from)
                    .collect(),
                buffers: operation.buffers.iter().map(BufferAccess::from).collect(),
            }
        })
        .collect()
}

fn vertex_allocations(
    operations: &worldrunner_render_program::unity::offscreen::OffscreenOperations,
) -> Vec<Vec<worldrunner_render_post::contracts::AllocationKey>> {
    operations
        .operations()
        .iter()
        .filter_map(|operation| match &operation.work {
            TypedWork::Draws { .. } => Some(
                operation
                    .buffers
                    .iter()
                    .filter(|usage| usage.kind == BufferUseKind::Vertex)
                    .map(|usage| usage.view.allocation())
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

fn assert_same_plan(
    actual: &worldrunner_render_program::unity::offscreen::OffscreenOperations,
    expected: &worldrunner_render_program::unity::offscreen::OffscreenOperations,
) {
    assert_eq!(signature_of(actual), signature_of(expected));
    assert_eq!(actual.constants_use(), expected.constants_use());
    assert_eq!(actual.planned_draws(), expected.planned_draws());
    assert_eq!(actual.looked_up_textures(), expected.looked_up_textures());
    assert_eq!(
        actual.missing_texture_draws(),
        expected.missing_texture_draws()
    );
}

#[test]
fn signed_zero_and_nan_payload_uniform_changes_match_cold_ordered_work() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    let mut previous = None;
    for bits in [0, 0x8000_0000, 0x7fc0_0001, 0x7fc0_0042] {
        frame
            .materials
            .get_mut(&MaterialId(1))
            .unwrap()
            .properties
            .values
            .set(
                "_Tint",
                PropertyValue::Vector([f32::from_bits(bits), 0.5, 0.25, 1.0]),
            );
        let actual = signature(&mut retained, &frame);
        let mut cold = noop();
        two_passes(&mut cold);
        assert_eq!(
            actual,
            signature(&mut cold, &frame),
            "value bits {bits:08x}"
        );
        if let Some(previous) = previous {
            assert_ne!(actual, previous, "distinct bits must change the upload");
        }
        previous = Some(actual);
    }
}

#[test]
fn replacement_shader_matches_cold_ordered_operations() {
    let mut retained = noop();
    let frame = two_passes(&mut retained);
    signature(&mut retained, &frame);
    replace_shader(&mut retained);
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    two_passes(&mut cold);
    replace_shader(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

fn replace_shader(rig: &mut Rig) {
    let replacement = camera_passes();
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(replacement.shader, replacement.chunks).unwrap(),
    );
}

#[test]
fn visibility_change_matches_cold_ordered_operations() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    frame.cameras.get_mut(&CAMERA).unwrap().culling_mask = u32::MAX;
    let first = signature(&mut retained, &frame);
    frame.cameras.get_mut(&CAMERA).unwrap().culling_mask = 1 << LEFT;
    let actual = signature(&mut retained, &frame);
    assert_ne!(actual, first);

    let mut cold = noop();
    two_passes(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

#[test]
fn render_queue_order_change_matches_cold_ordered_operations() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    frame.cameras.get_mut(&CAMERA).unwrap().culling_mask = u32::MAX;
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .values
        .set("_Tint", PropertyValue::Vector([0.25, 0.75, 0.5, 1.0]));
    let first = signature(&mut retained, &frame);
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .render_queue = 1000;
    let before = retained.runtime.stats();
    let actual = signature(&mut retained, &frame);
    assert_ne!(
        actual, first,
        "swapped draws must exchange first-occurrence uploads"
    );

    let mut cold = noop();
    two_passes(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
    let after = retained.runtime.stats();
    assert_eq!(after.plans_selected - before.plans_selected, 0);
    assert_eq!(after.plans_reused - before.plans_reused, 3);
}

#[test]
fn texture_identity_change_matches_cold_ranges_versions_and_uploads() {
    const ALTERNATE: TextureId = TextureId(13);
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    signature(&mut retained, &frame);
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .texture = ALTERNATE;
    set_alternate_texture(&mut retained, ALTERNATE, None);
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    two_passes(&mut cold);
    set_alternate_texture(&mut cold, ALTERNATE, None);
    assert_eq!(actual, signature(&mut cold, &frame));
}

#[test]
fn sampler_state_change_matches_cold_ranges_versions_and_uploads() {
    let mut retained = noop();
    let frame = two_passes(&mut retained);
    signature(&mut retained, &frame);
    set_albedo_sampler(
        &mut retained,
        SamplerState::new(Wrap::Repeat, Wrap::Repeat, Filter::Point),
    );
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    two_passes(&mut cold);
    set_albedo_sampler(
        &mut cold,
        SamplerState::new(Wrap::Repeat, Wrap::Repeat, Filter::Point),
    );
    assert_eq!(actual, signature(&mut cold, &frame));
}

fn set_albedo_sampler(rig: &mut Rig, sampler: SamplerState) {
    let mut input = source(ALBEDO.0, [1, 1], vec![255; 4]);
    input.sampler = Some(sampler);
    rig.state.set_texture(&mut rig.runtime, &input).unwrap();
}

fn set_alternate_texture(rig: &mut Rig, id: TextureId, sampler: Option<SamplerState>) {
    let mut input = source(id.0, [1, 1], vec![255; 4]);
    input.sampler = sampler;
    rig.state.set_texture(&mut rig.runtime, &input).unwrap();
}

#[test]
fn effective_state_change_matches_cold_ordered_operations() {
    let mut retained = noop();
    let mut frame = with_state_read(&mut retained);
    signature(&mut retained, &frame);
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_FrameColorMask", PropertyValue::Float(0.0));
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    with_state_read(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

#[test]
fn material_override_change_matches_cold_ordered_operations() {
    let mut retained = noop();
    let mut frame = with_state_read(&mut retained);
    signature(&mut retained, &frame);
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .values
        .set("_FrameColorMask", PropertyValue::Float(0.0));
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    with_state_read(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

#[test]
fn material_keyword_change_matches_cold_ordered_operations() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    signature(&mut retained, &frame);
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .keywords
        .push("UNUSED_RED_CASE".to_owned());
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    two_passes(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

#[test]
fn mesh_identity_change_matches_cold_checked_ranges_and_versions() {
    let mut retained = noop();
    let mut frame = with_state_read(&mut retained);
    signature(&mut retained, &frame);
    let mesh = MeshId(13);
    retained
        .state
        .set_mesh(&mut retained.runtime, mesh, &quad(0.25))
        .unwrap();
    frame.renderers.get_mut(&RendererId(2)).unwrap().mesh = mesh;
    let actual = signature(&mut retained, &frame);

    let mut cold = noop();
    let mut cold_frame = with_state_read(&mut cold);
    cold.state
        .set_mesh(&mut cold.runtime, mesh, &quad(0.25))
        .unwrap();
    cold_frame.renderers.get_mut(&RendererId(2)).unwrap().mesh = mesh;
    assert_eq!(actual, signature(&mut cold, &cold_frame));
}

#[test]
fn an_earlier_writer_to_a_sampled_texture_matches_cold_versions_and_ranges() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    let mut written = texture(ALBEDO.0, [8, 8]);
    written.mips = 2;
    frame.render_textures.push(written);
    let writer = |mip| Record::Clear {
        target: Attachments::single(
            Some(Attachment {
                texture: ALBEDO,
                mip,
            }),
            None,
        ),
        clear: Clear {
            color: Some([0.0, 0.0, 1.0, 1.0]),
            ..Clear::default()
        },
    };
    let reader = frame.records[1].clone();
    frame.records.splice(0..0, [writer(0), reader, writer(0)]);
    let first = signature(&mut retained, &frame);
    assert_eq!(sampled_mips(&first), [(0..1, 1), (0..1, 2)]);

    frame.records[2] = writer(1);
    let actual = signature(&mut retained, &frame);
    assert_eq!(sampled_mips(&actual), [(0..1, 1), (0..1, 1), (1..2, 2)]);
    let mut cold = noop();
    two_passes(&mut cold);
    assert_eq!(actual, signature(&mut cold, &frame));
}

fn sampled_mips(operations: &[Operation]) -> Vec<(Range<u32>, u32)> {
    operations
        .iter()
        .flat_map(|op| &op.textures)
        .filter(|usage| usage.kind == UseKind::Sampled)
        .map(|usage| (usage.range.mips.clone(), usage.version))
        .collect()
}

#[test]
fn a_sampled_binding_shared_with_an_earlier_record_still_refuses_feedback() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    frame.render_textures.push(texture(ALBEDO.0, [8, 8]));
    frame.records.push(Record::CameraRender {
        camera: CameraId(2),
        target: ALBEDO,
    });
    for _ in 0..2 {
        let operations = retained.build(&frame).unwrap();
        assert_eq!(operations.planned_draws(), 2);
        assert_eq!(operations.camera_draws()[2].feedback_loop, 1);
        let refused = operations.feedback_loop_draws();
        assert_eq!(refused.len(), 1);
        assert_eq!((refused[0].texture, refused[0].draws), (ALBEDO, 1));
    }
}

#[test]
fn replayed_list_effects_match_cold_operations_and_reported_counts() {
    let mut retained = noop();
    let mut frame = two_passes(&mut retained);
    signature(&mut retained, &frame);
    let before = retained.runtime.stats();
    let replayed = retained.build(&frame).unwrap();
    let after = retained.runtime.stats();

    let mut cold = noop();
    two_passes(&mut cold);
    let planned = cold.build(&frame).unwrap();

    assert!(after.lists_replayed > before.lists_replayed);
    assert_eq!(after.lists_built - before.lists_built, 0);
    assert!(!replayed.looked_up_textures().is_empty());
    assert!(replayed.constants_use().shared > 0);
    let replayed_vertex_allocations = vertex_allocations(&replayed);
    let cold_vertex_allocations = vertex_allocations(&planned);
    for allocations in [&replayed_vertex_allocations, &cold_vertex_allocations] {
        assert!(allocations.len() >= 2);
        assert!(allocations.iter().all(|operation| !operation.is_empty()));
        assert!(
            allocations[0]
                .iter()
                .any(|allocation| allocations[1].contains(allocation))
        );
    }
    assert_same_plan(&replayed, &planned);

    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .remove("_Albedo");
    let missing = retained.build(&frame).unwrap();
    let mut cold_missing = noop();
    two_passes(&mut cold_missing);
    let missing_planned = cold_missing.build(&frame).unwrap();
    assert!(!missing.missing_texture_draws().is_empty());
    assert_same_plan(&missing, &missing_planned);
}
