use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::contracts::{
    AccessMode, AllocationKey, BufferUseKind, CompiledOperations, ContractError, RasterId,
    TypedOperation, TypedWork, UseKind,
};
use worldrunner_render_post::{AttachmentLoad, ResourceRef};

use super::frame::{
    Attachment, Attachments, Clear, OffscreenFrame, Record, RenderDimension, RenderTextureSpec,
};
use super::{OffscreenOperations, OffscreenState, ProgramArena, ProgramRuntime};
use crate::ids::TextureId;
use crate::offscreen::{AdmissionError, ObservationError};

const SCREEN: TextureId = TextureId(430);
const OTHER: TextureId = TextureId(431);
const TARGET_FORMAT: u32 = 8;

struct Rig {
    device: wgpu::Device,
    authority: SubmissionAuthority,
    runtime: ProgramRuntime,
    arena: ProgramArena,
    state: OffscreenState,
}

impl Rig {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let authority = SubmissionAuthority::new(queue);
        let runtime =
            ProgramRuntime::new(device.clone(), authority.clone(), AllocationBudget(1 << 20));
        let limits = device.limits();
        let mut configuration = Configuration::new(
            &authority,
            (),
            AllocationSet::default(),
            &limits,
            AllocationBudget(1 << 30),
        )
        .expect("configuration");
        let reservation = configuration
            .reserve::<()>(&limits, ProgramRuntime::arena_allocations(1 << 20), None)
            .expect("arena reservation");
        let arena = runtime.open_arena(reservation).expect("arena");
        let state = OffscreenState::new(&runtime);
        Self {
            device,
            authority,
            runtime,
            arena,
            state,
        }
    }

    fn build_terminal(&mut self) -> OffscreenOperations {
        self.state
            .build_with_terminal(&mut self.runtime, &self.arena, &two_clear_frame(), SCREEN)
            .expect("both authored clears and terminal readback build")
    }

    fn build_clear_packet(&mut self, count: usize) -> crate::offscreen::PendingOffscreen {
        self.state
            .build(&mut self.runtime, &self.arena, &many_clear_frame(count))
            .expect("generated clear frame builds")
            .into_pending()
    }
}

fn many_clear_frame(count: usize) -> OffscreenFrame {
    let render_textures: Vec<_> = (0..count)
        .map(|index| target(TextureId(500 + u64::try_from(index).unwrap())))
        .collect();
    let records = render_textures
        .iter()
        .map(|texture| Record::Clear {
            target: Attachments::single(
                Some(Attachment {
                    texture: texture.id,
                    mip: 0,
                }),
                None,
            ),
            clear: Clear {
                color: Some([0.25, 0.5, 0.75, 1.0]),
                ..Clear::default()
            },
        })
        .collect();
    OffscreenFrame {
        render_textures,
        records,
        ..OffscreenFrame::default()
    }
}

fn set_operation_id(operation: &mut TypedOperation, id: RasterId) {
    operation.id = id;
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        panic!("generated clear is a raster operation");
    };
    pass.id = id;
}

fn invalidate_clear(operation: &mut TypedOperation) {
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        panic!("generated clear is a raster operation");
    };
    pass.colors[0].as_mut().unwrap().load = AttachmentLoad::ClearDepth(0.5);
}

#[test]
fn admits_small_and_large_clear_packets_in_authored_order() {
    for count in [4, 192, 193, 256] {
        let mut rig = Rig::new();
        let frame = rig.authority.begin(&rig.device).expect("admission frame");
        let pending = rig.build_clear_packet(count);
        let expected: Vec<_> = pending
            .operations
            .iter()
            .map(|operation| operation.id)
            .collect();
        assert_eq!(expected.len(), count);
        let admitted = pending.admit(&frame).expect("valid packet admitted");
        assert_eq!(admitted.ids().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn first_refusal_follows_packet_order_and_checks_identity_before_payload() {
    for count in [4, 192, 193, 256] {
        let last = count - 1;
        for (invalid, duplicate) in [(last - 1, last), (last, last - 1), (last, last)] {
            let mut rig = Rig::new();
            let frame = rig.authority.begin(&rig.device).expect("admission frame");
            let mut pending = rig.build_clear_packet(count);
            assert_eq!(pending.operations.len(), count);
            let repeated = pending.operations[0].id;
            set_operation_id(&mut pending.operations[duplicate], repeated);
            invalidate_clear(&mut pending.operations[invalid]);
            let invalid_id = pending.operations[invalid].id;
            let result = pending.admit(&frame);
            if invalid < duplicate {
                assert!(matches!(result,
                    Err(AdmissionError::Contract(ContractError::Pass { pass, source }))
                        if pass == invalid_id && matches!(*source, ContractError::Raster(id) if id == invalid_id)
                ));
            } else {
                assert!(matches!(result,
                    Err(AdmissionError::Contract(ContractError::Raster(actual))) if actual == repeated
                ));
            }
        }
    }
}

fn two_clear_frame() -> OffscreenFrame {
    OffscreenFrame {
        render_textures: vec![target(SCREEN), target(OTHER)],
        records: vec![
            Record::Clear {
                target: Attachments::single(
                    Some(Attachment {
                        texture: OTHER,
                        mip: 0,
                    }),
                    None,
                ),
                clear: Clear {
                    color: Some([0.125, 0.25, 0.5, 1.0]),
                    ..Clear::default()
                },
            },
            Record::Clear {
                target: Attachments::single(
                    Some(Attachment {
                        texture: SCREEN,
                        mip: 0,
                    }),
                    None,
                ),
                clear: Clear {
                    color: Some([0.75, 0.5, 0.25, 1.0]),
                    ..Clear::default()
                },
            },
        ],
        ..OffscreenFrame::default()
    }
}

fn clear_other_then_copy_to_screen_frame() -> OffscreenFrame {
    OffscreenFrame {
        render_textures: vec![target(SCREEN), target(OTHER)],
        records: vec![
            Record::Clear {
                target: Attachments::single(
                    Some(Attachment {
                        texture: OTHER,
                        mip: 0,
                    }),
                    None,
                ),
                clear: Clear {
                    color: Some([0.125, 0.25, 0.5, 1.0]),
                    ..Clear::default()
                },
            },
            Record::CopyTexture {
                source: OTHER,
                source_element: 0,
                source_mip: 0,
                target: SCREEN,
                target_element: 0,
                target_mip: 0,
            },
        ],
        ..OffscreenFrame::default()
    }
}

fn target(id: TextureId) -> RenderTextureSpec {
    RenderTextureSpec {
        id,
        size: [17, 9],
        dimension: RenderDimension::D2,
        graphics_format: TARGET_FORMAT,
        depth_bits: 0,
        depth_stencil_format: 0,
        mips: 1,
        srgb: false,
        generation: 0,
    }
}

fn assert_color(actual: [f64; 4], expected: [f64; 4]) {
    assert_eq!(actual.map(f64::to_bits), expected.map(f64::to_bits));
}

fn clear_payload(operation: &TypedOperation) -> [f64; 4] {
    let TypedWork::Draws { pass, draws } = &operation.work else {
        panic!("authored clear compiles to a typed raster operation");
    };
    assert!(draws.is_empty());
    let Some(color) = pass.colors[0].as_ref() else {
        panic!("authored clear retains its color attachment");
    };
    let AttachmentLoad::ClearColor(value) = color.load else {
        panic!("authored clear retains its exact clear payload");
    };
    [value.r, value.g, value.b, value.a]
}

fn change_clear_payload(operation: &mut TypedOperation) {
    let TypedWork::Draws { pass, draws } = &mut operation.work else {
        panic!("authored clear compiles to a typed raster operation");
    };
    assert!(draws.is_empty());
    pass.colors[0].as_mut().unwrap().load = AttachmentLoad::ClearColor(wgpu::Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    });
}

fn insert_decoy(operations: &mut OffscreenOperations) -> (TypedOperation, RasterId) {
    let _decoy_image = operations.read_back(OTHER, 0, 0).expect("decoy readback");
    let decoy = operations.operations.pop().expect("decoy operation");
    let decoy_id = decoy.id;
    operations.operations.insert(1, decoy.clone());
    (decoy, decoy_id)
}

fn assert_shifted_authored_clears(
    ids: &[RasterId],
    original: &[TypedOperation],
    decoy: RasterId,
    terminal: RasterId,
) {
    assert_eq!(ids, &[original[0].id, decoy, original[1].id, terminal]);
}

fn assert_frozen_fixture(operations: &OffscreenOperations, image: &super::readback::PendingImage) {
    assert_eq!(operations.operations().len(), 3);
    assert_color(
        clear_payload(&operations.operations()[0]),
        [0.125, 0.25, 0.5, 1.0],
    );
    assert_color(
        clear_payload(&operations.operations()[1]),
        [0.75, 0.5, 0.25, 1.0],
    );
    let TypedWork::ReadbackTexture {
        source,
        destination,
        bytes_per_row,
        rows_per_image,
    } = &operations.operations()[2].work
    else {
        panic!("the final operation is the raw-screen typed readback");
    };
    assert_eq!(source.view.version(), 1);
    assert_eq!(source.view.range().mips, 0..1);
    assert_eq!(source.view.range().layers, 0..1);
    assert_eq!(source.extent, [17, 9]);
    assert_eq!(
        source.view.view().texture(),
        operations.tracker.primary_texture(SCREEN).unwrap()
    );
    assert_eq!((*bytes_per_row, *rows_per_image), (256, 9));
    assert_eq!(image.size(), [17, 9]);
    assert_eq!(image.format(), wgpu::TextureFormat::Rgba8Unorm);
    let staging_writers = operations
        .operations()
        .iter()
        .filter(|operation| match &operation.work {
            TypedWork::ReadbackTexture {
                destination: writer,
                ..
            } => writer.allocation() == destination.allocation(),
            _ => false,
        })
        .count();
    assert_eq!(staging_writers, 1, "terminal staging has one typed writer");
}

fn assert_copy_access_rows(compiled: &CompiledOperations) {
    let TypedWork::CopyTexture {
        source,
        destination,
    } = &compiled.operations()[2].work
    else {
        panic!("the ordinary SCREEN writer is a typed texture copy");
    };
    let Some(([read, write], [])) = compiled.operation_accesses(2) else {
        panic!("the compiled texture copy has exactly two indexed texture rows");
    };
    assert_eq!(read.view.allocation(), source.view.allocation());
    assert_eq!(read.view.version(), source.view.version());
    assert_eq!(read.view.range(), source.view.range());
    assert_eq!(read.view.view().texture(), source.view.view().texture());
    assert_eq!(
        (read.kind, read.access, read.before, read.store),
        (
            UseKind::Copy,
            AccessMode::Read,
            Some(source.view.version()),
            true
        )
    );
    assert_eq!(write.view.allocation(), destination.view.allocation());
    assert_eq!(write.view.version(), destination.view.version());
    assert_eq!(write.view.range(), destination.view.range());
    assert_eq!(
        write.view.view().texture(),
        destination.view.view().texture()
    );
    assert_eq!(
        (write.kind, write.access, write.before, write.store),
        (UseKind::Copy, AccessMode::Write, None, true)
    );
    assert_eq!((source.before, destination.before), (None, Some(0)));
}

fn assert_staged_terminal_rows(compiled: &CompiledOperations) {
    let TypedWork::ReadbackTexture { source, .. } = &compiled.operations()[3].work else {
        panic!("the last staged operation reads back SCREEN");
    };
    let Some((reads, writes)) = compiled.operation_accesses(3) else {
        panic!("the staged terminal readback has indexed resource rows");
    };
    assert_eq!(reads.len(), 1);
    assert_eq!(
        (reads[0].view.allocation(), reads[0].view.version()),
        (source.view.allocation(), source.view.version())
    );
    assert_eq!(
        (
            reads[0].kind,
            reads[0].access,
            reads[0].before,
            reads[0].store
        ),
        (
            UseKind::Copy,
            AccessMode::Read,
            Some(source.view.version()),
            true
        )
    );
    assert_eq!(writes.len(), 9);
    assert!(writes.iter().enumerate().all(|(row, write)| {
        write.view.range() == (row as u64 * 256..row as u64 * 256 + 68)
            && (write.kind, write.access, write.before)
                == (BufferUseKind::Copy, AccessMode::Write, None)
    }));
}

fn assert_unobserved_copy_compiles() {
    let mut rig = Rig::new();
    let mut operations = rig
        .state
        .build(
            &mut rig.runtime,
            &rig.arena,
            &clear_other_then_copy_to_screen_frame(),
        )
        .expect("ordinary clear and copy build");
    let (decoy, _) = insert_decoy(&mut operations);
    operations
        .read_back(SCREEN, 0, 0)
        .expect("stage SCREEN readback");
    let pending = operations.into_pending();
    let compiled = pending
        .registry
        .compile_operations_with_reads(
            &pending.device,
            pending.operations.clone(),
            pending.reads.clone(),
        )
        .expect("ordinary compiler accepts the complete texture copy");
    assert_eq!(compiled.operations()[1].id, decoy.id);
    assert_copy_access_rows(&compiled);
    assert_staged_terminal_rows(&compiled);
}

#[test]
fn full_copy_terminal_ancestry_matches_compiled_copy_rows() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("original frame");
    let serial = rig.authority.submitted_serial();
    assert_unobserved_copy_compiles();
    let mut operations = rig
        .state
        .build_with_terminal(
            &mut rig.runtime,
            &rig.arena,
            &clear_other_then_copy_to_screen_frame(),
            SCREEN,
        )
        .expect("first build certifies ordinary-valid whole-copy ancestry");
    let (decoy, _) = insert_decoy(&mut operations);
    let mut pending = operations.into_pending();
    pending
        .terminal
        .as_mut()
        .expect("sealed terminal check")
        .register_readback(1, &decoy)
        .expect("register the early diagnostic");
    let admitted = pending.admit(&frame).expect("admit frozen whole-copy path");
    assert_eq!(
        admitted.ordinary_operation_indices(),
        Some([0, 2].as_slice())
    );
    assert_copy_access_rows(admitted.compiled());
    assert_staged_terminal_rows(admitted.compiled());
    assert_eq!(rig.authority.submitted_serial(), serial);
    drop(frame);
}

#[test]
fn admits_frozen_clears_with_registered_decoy_and_terminal_readback() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("original frame");
    let mut operations = rig.build_terminal();
    let terminal_image = operations
        .take_terminal_image()
        .expect("terminal screen readback");
    assert_frozen_fixture(&operations, &terminal_image);
    let original = operations.operations()[..2].to_vec();
    let (decoy, decoy_id) = insert_decoy(&mut operations);
    let terminal_id = operations.operations[3].id;
    assert_eq!(operations.operations[0].id, original[0].id);
    assert_eq!(operations.operations[2].id, original[1].id);
    let mut pending = operations.into_pending();
    let terminal = pending.terminal.as_mut().expect("sealed terminal check");
    terminal
        .register_readback(1, &decoy)
        .expect("register the authored early diagnostic");
    assert_eq!(terminal.original_to_admitted.as_slice(), &[0, 2]);
    let admitted = pending.admit(&frame).expect("registered readback admitted");
    assert_eq!(
        admitted.ordinary_operation_indices(),
        Some([0, 2].as_slice())
    );
    let admitted_ids: Vec<_> = admitted.ids().collect();
    assert_shifted_authored_clears(&admitted_ids, &original, decoy_id, terminal_id);
    let compiled = admitted.compiled();
    assert_eq!(compiled.operations().len(), 4);
    assert_color(
        clear_payload(&compiled.operations()[0]),
        [0.125, 0.25, 0.5, 1.0],
    );
    assert_color(
        clear_payload(&compiled.operations()[2]),
        [0.75, 0.5, 0.25, 1.0],
    );
    let TypedWork::ReadbackTexture {
        bytes_per_row,
        rows_per_image,
        ..
    } = &compiled.operations()[3].work
    else {
        panic!("compiled terminal operation remains the terminal readback");
    };
    assert_eq!((*bytes_per_row, *rows_per_image), (256, 9));
    assert_eq!(rig.authority.submitted_serial(), 0);
    drop(frame);
}

#[test]
fn rejects_same_id_clear_payload_mutation_after_terminal_freeze() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("original frame");
    let serial = rig.authority.submitted_serial();
    let mut operations = rig.build_terminal();
    let frozen = operations.operations()[1].clone();
    let terminal_image = operations
        .take_terminal_image()
        .expect("freeze terminal screen readback");
    change_clear_payload(&mut operations.operations[1]);
    assert_eq!(operations.operations[1].id, frozen.id);
    assert_ne!(
        clear_payload(&operations.operations[1]).map(f64::to_bits),
        clear_payload(&frozen).map(f64::to_bits)
    );
    let pending = operations.into_pending();
    assert!(
        pending
            .registry
            .compile_operations_with_reads(
                &pending.device,
                pending.operations.clone(),
                pending.reads.clone()
            )
            .is_ok()
    );
    let result = pending.admit(&frame);
    assert!(matches!(
        result,
        Err(AdmissionError::Observation(ObservationError::Terminal(message)))
            if message == "admitted terminal writer path changed"
    ));
    assert_eq!(terminal_image.size(), [17, 9]);
    assert_eq!(rig.authority.submitted_serial(), serial);
}

#[test]
fn refuses_an_unregistered_early_readback() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("original frame");
    let mut operations = rig.build_terminal();
    let _ = insert_decoy(&mut operations);
    let pending = operations.into_pending();
    let result = pending.admit(&frame);
    assert!(matches!(
        result,
        Err(AdmissionError::Observation(ObservationError::Map(message)))
            if message == "ordinary and diagnostic roster does not cover the prefix"
    ));
    assert_eq!(rig.authority.submitted_serial(), 0);
}

#[test]
fn rejects_a_wrong_original_to_admitted_position() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("original frame");
    let serial = rig.authority.submitted_serial();
    let mut operations = rig.build_terminal();
    let (decoy, _) = insert_decoy(&mut operations);
    let mut pending = operations.into_pending();
    let terminal = pending.terminal.as_mut().expect("sealed terminal check");
    terminal
        .register_readback(1, &decoy)
        .expect("register the authored early diagnostic");
    terminal.original_to_admitted[1] = 1;
    let result = pending.admit(&frame);
    assert!(matches!(
        result,
        Err(AdmissionError::Observation(ObservationError::Map(message)))
            if message == "original-to-admitted positions do not match the diagnostic gaps"
    ));
    assert_eq!(rig.authority.submitted_serial(), serial);
}

fn stage_read(
    operations: &mut OffscreenOperations,
    texture: TextureId,
) -> (AllocationKey, AllocationKey) {
    operations.read_back(texture, 0, 0).expect("stage readback");
    let TypedWork::ReadbackTexture {
        source,
        destination,
        ..
    } = &operations.operations().last().unwrap().work
    else {
        panic!("read_back must append a texture readback");
    };
    assert_eq!(
        source.view.view().texture(),
        operations.tracker.primary_texture(texture).unwrap()
    );
    (source.view.allocation(), destination.allocation())
}

#[test]
fn diagnostic_external_keys_list_only_staging_destinations() {
    let mut rig = Rig::new();
    let mut operations = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &two_clear_frame())
        .unwrap();
    assert_eq!(operations.diagnostic_external_keys(), Some(Vec::new()));
    let (screen, first) = stage_read(&mut operations, SCREEN);
    let (other, second) = stage_read(&mut operations, OTHER);
    let keys = operations
        .diagnostic_external_keys()
        .expect("standalone reads");
    assert_ne!(first, second);
    assert_eq!(keys, [first, second]);
    assert!(!keys.contains(&screen));
    assert!(!keys.contains(&other));
}

#[test]
fn diagnostic_external_keys_are_unavailable_after_export() {
    let mut rig = Rig::new();
    let mut operations = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &two_clear_frame())
        .unwrap();
    let resource = ResourceRef::new("export");
    operations
        .export(SCREEN, 0, 0, resource)
        .expect("export written screen");
    assert!(operations.exports(resource));
    assert_eq!(operations.diagnostic_external_keys(), None);
}

#[test]
fn diagnostic_external_keys_stay_unavailable_after_taking_the_terminal_image() {
    let mut rig = Rig::new();
    let mut operations = rig.build_terminal();
    assert!(operations.exports.is_empty());
    assert_eq!(operations.diagnostic_external_keys(), None);
    assert!(operations.take_terminal_image().is_some());
    assert_eq!(operations.diagnostic_external_keys(), None);
}

#[test]
fn admitted_export_and_texture_writer_follow_final_access_after_decoy() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let resource = ResourceRef::new("screen");
    let mut operations = rig
        .state
        .build(
            &mut rig.runtime,
            &rig.arena,
            &clear_other_then_copy_to_screen_frame(),
        )
        .expect("ordinary clear and copy build");
    let texture = operations
        .tracker
        .primary_texture(SCREEN)
        .expect("screen texture")
        .clone();
    let other_texture = operations
        .tracker
        .primary_texture(OTHER)
        .expect("other texture")
        .clone();
    operations
        .export(SCREEN, 0, 0, resource)
        .expect("export the screen writer");
    let (decoy, _) = insert_decoy(&mut operations);
    operations
        .read_back(SCREEN, 0, 0)
        .expect("stage trailing readback");
    let first_id = operations.operations()[0].id;
    let writer_id = operations.operations()[2].id;
    let trailing_readback_id = operations.operations()[3].id;
    let TypedWork::CopyTexture { destination, .. } = &operations.operations()[2].work else {
        panic!("the final screen writer is the copy");
    };
    let allocation = destination.view.allocation();
    let version = destination.view.version();
    let pending = operations.into_pending();
    let admitted = pending.admit(&frame).expect("admit ordinary writer");

    let ids: Vec<_> = admitted.ids().collect();
    assert_eq!(ids, [first_id, decoy.id, writer_id, trailing_readback_id]);
    let exported = admitted
        .export_writer(resource, &texture)
        .expect("export resolves to its physical writer");
    assert_eq!(exported.operation(), writer_id);
    assert_eq!(exported.operation_index(), 2);
    assert_eq!(exported.allocation(), allocation);
    assert_eq!(exported.version(), version);

    let physical = admitted
        .texture_writer(&texture, 0, 0)
        .expect("physical lookup resolves without relying on export name");
    assert_eq!(physical.operation(), writer_id);
    assert_eq!(physical.operation_index(), 2);
    assert_eq!(physical.allocation(), allocation);
    assert_eq!(physical.version(), version);
    assert!(admitted.export_writer(resource, &other_texture).is_none());
    assert!(
        admitted
            .export_writer(ResourceRef::new("other"), &texture)
            .is_none()
    );
    assert!(
        admitted
            .export_writer(
                ResourceRef {
                    layer: 1,
                    ..resource
                },
                &texture,
            )
            .is_none()
    );
}

fn repeated_screen_clear_frame() -> OffscreenFrame {
    OffscreenFrame {
        render_textures: vec![target(SCREEN)],
        records: vec![SCREEN, SCREEN]
            .into_iter()
            .map(|texture| Record::Clear {
                target: Attachments::single(Some(Attachment { texture, mip: 0 }), None),
                clear: Clear {
                    color: Some([0.25, 0.5, 0.75, 1.0]),
                    ..Clear::default()
                },
            })
            .collect(),
        ..OffscreenFrame::default()
    }
}

fn color_then_depth_clear_frame() -> OffscreenFrame {
    let mut render_texture = target(SCREEN);
    render_texture.depth_bits = 24;
    let target = Attachments::single(
        Some(Attachment {
            texture: SCREEN,
            mip: 0,
        }),
        Some(Attachment {
            texture: SCREEN,
            mip: 0,
        }),
    );
    OffscreenFrame {
        render_textures: vec![render_texture],
        records: vec![
            Record::Clear {
                target: target.clone(),
                clear: Clear {
                    color: Some([0.25, 0.5, 0.75, 1.0]),
                    ..Clear::default()
                },
            },
            Record::Clear {
                target,
                clear: Clear {
                    depth: Some(0.5),
                    ..Clear::default()
                },
            },
        ],
        ..OffscreenFrame::default()
    }
}

#[test]
fn depth_only_clear_preserves_the_prior_color_writer() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let operations = rig
        .state
        .build(
            &mut rig.runtime,
            &rig.arena,
            &color_then_depth_clear_frame(),
        )
        .expect("color and depth clears build");
    assert_eq!(operations.operations().len(), 2);
    let texture = operations
        .tracker
        .primary_texture(SCREEN)
        .expect("screen texture")
        .clone();
    let first_id = operations.operations()[0].id;
    let second_id = operations.operations()[1].id;
    let TypedWork::Draws { pass: first, draws } = &operations.operations()[0].work else {
        panic!("the first operation clears color");
    };
    assert!(draws.is_empty());
    let first_color = first.colors[0].as_ref().expect("first color attachment");
    let allocation = first_color.view.allocation();
    let first_version = first_color.view.version();
    assert_eq!(
        first_color.load,
        AttachmentLoad::ClearColor(wgpu::Color {
            r: 0.25,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        })
    );
    let TypedWork::Draws {
        pass: second,
        draws,
    } = &operations.operations()[1].work
    else {
        panic!("the second operation clears depth");
    };
    assert!(draws.is_empty());
    let second_color = second.colors[0]
        .as_ref()
        .expect("preserved color attachment");
    assert_eq!(second_color.load, AttachmentLoad::Load);
    assert_eq!(second_color.store, wgpu::StoreOp::Store);
    assert_eq!(second_color.view.allocation(), allocation);
    assert_eq!(second_color.view.version(), first_version + 1);
    assert!(
        second
            .depth
            .as_ref()
            .is_some_and(|depth| matches!(depth.load, AttachmentLoad::ClearDepth(_)))
    );
    let admitted = operations
        .into_pending()
        .admit(&frame)
        .expect("admit mixed color and depth packet");
    let writer = admitted
        .texture_writer(&texture, 0, 0)
        .expect("the color cell has a writer");
    assert_eq!(writer.operation(), first_id);
    assert_eq!(writer.operation_index(), 0);
    assert_eq!(writer.allocation(), allocation);
    assert_eq!(writer.version(), first_version);
    assert_ne!(first_id, second_id);
}

#[test]
fn texture_writer_distinguishes_first_and_subsequent_write_to_a_cell() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let mut operations = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &repeated_screen_clear_frame())
        .expect("two writes to the same cell build");
    let texture = operations
        .tracker
        .primary_texture(SCREEN)
        .expect("screen texture")
        .clone();
    let first_id = operations.operations()[0].id;
    let second_id = operations.operations()[1].id;
    let TypedWork::Draws { pass: first, .. } = &operations.operations()[0].work else {
        panic!("the initial writer is a clear pass");
    };
    let first_version = first.colors[0].as_ref().unwrap().view.version();
    let TypedWork::Draws { pass: second, .. } = &operations.operations()[1].work else {
        panic!("the subsequent writer is a clear pass");
    };
    let allocation = second.colors[0].as_ref().unwrap().view.allocation();
    let second_version = second.colors[0].as_ref().unwrap().view.version();
    assert_ne!(first_id, second_id);
    assert_eq!(first_version, 1);
    assert_eq!(second_version, 2);
    operations
        .read_back(SCREEN, 0, 0)
        .expect("a later read is not a writer");
    let admitted = operations
        .into_pending()
        .admit(&frame)
        .expect("admit repeated cell writes");
    let writer = admitted
        .texture_writer(&texture, 0, 0)
        .expect("the physical cell has a writer");
    assert_eq!(writer.operation(), second_id);
    assert_eq!(writer.operation_index(), 1);
    assert_eq!(writer.allocation(), allocation);
    assert_eq!(writer.version(), second_version);
}

#[test]
fn physical_writer_lookup_does_not_require_an_export() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let mut operations = rig
        .state
        .build(
            &mut rig.runtime,
            &rig.arena,
            &clear_other_then_copy_to_screen_frame(),
        )
        .expect("ordinary clear and copy build");
    let texture = operations
        .tracker
        .primary_texture(SCREEN)
        .expect("screen texture")
        .clone();
    let resource = ResourceRef::new("unexported");
    let writer_id = operations.operations()[1].id;
    let TypedWork::CopyTexture { destination, .. } = &operations.operations()[1].work else {
        panic!("the screen writer is the copy");
    };
    let allocation = destination.view.allocation();
    let version = destination.view.version();
    operations
        .read_back(SCREEN, 0, 0)
        .expect("stage trailing readback");
    let admitted = operations
        .into_pending()
        .admit(&frame)
        .expect("admit packet without an export");
    let physical = admitted
        .texture_writer(&texture, 0, 0)
        .expect("host can still resolve the physical writer");
    assert_eq!(physical.operation(), writer_id);
    assert_eq!(physical.operation_index(), 1);
    assert_eq!(physical.allocation(), allocation);
    assert_eq!(physical.version(), version);
    assert!(admitted.export_writer(resource, &texture).is_none());
}

#[path = "content_writer_test.rs"]
mod content_writer_test;

#[path = "replay_metrics_test.rs"]
mod replay_metrics_test;
