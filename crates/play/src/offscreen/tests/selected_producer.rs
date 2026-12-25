//! Authored Play work selection and the device-free part of typed producer resolution.

use glam::{Mat4, Quat, Vec3};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::frame::{Attachment, Instances, Record};
use worldrunner_render_program::unity::offscreen::producer::{
    AuthoredProducer, Backing, ColorCell, ColorOutput, ColorSlotFact, OperationFact, OperationWork,
    RasterId, ResolveProducerError, ResolvedProducer, StageId, resolve_authored_producer,
};
use worldrunner_render_program::unity::shader::PassSelector;
use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, PropertyValue as WorldValue, RenderTextureId,
    TargetRef, WorldRenderTexture, WorldSampler, dimension,
};
use worldrunner_world_simulation::presentation::Camera;

use super::super::frame::{
    AdaptProducerError, Adapted, AuthoredProducerRequest, Available, RequestedOutput, Settings,
    adapt,
};
use super::super::ids;
use super::support::{available, camera, material, shader, snapshot, world};

const MESH: u64 = (1 << 41) + 5;
const VIEW_WORK: usize = 2;
const GENERATED_RECORD: usize = 2;
const DRAW_WORK: usize = 4;
const CLEAR_WORK: usize = 7;
const DRAW_RECORD: usize = 3;
const CLEAR_RECORD: usize = 5;
const DRAW_OP: usize = 5;
const CLEAR_OP: usize = 6;
const SLOT: usize = 1;
const MIP: u32 = 1;
const BACKING: Backing = Backing {
    allocation_id: 41,
    generation: 7,
};

struct Fixture {
    snapshot: GraphicsSnapshot,
    available: Available,
    material: MaterialId,
    auxiliary: TextureId,
    other_color: TextureId,
    output: ColorOutput,
}

fn texture(world: &mut World, mips: u32, auto: bool) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: 8,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: mips,
            srgb: false,
            dimension: dimension::TEX_2D,
            volume_depth: 1,
            auto_generate_mips: auto,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn draw_mesh(material: MaterialId, pass: i32, instances: u32) -> OffscreenWork {
    OffscreenWork::DrawMesh {
        mesh: MESH,
        matrix: Mat4::IDENTITY.to_cols_array(),
        material,
        submesh: 0,
        pass,
        block: None,
        instances,
    }
}

fn recorded_work(
    camera: worldrunner_world_simulation::ComponentHandle,
    auxiliary: RenderTextureId,
    other_color: RenderTextureId,
    selected_color: RenderTextureId,
    material: MaterialId,
    instances: u32,
) -> [OffscreenWork; 8] {
    let identity = Mat4::IDENTITY.to_cols_array();
    [
        OffscreenWork::CameraRender {
            camera,
            target: auxiliary,
        },
        OffscreenWork::SetRenderTarget {
            color: vec![
                TargetRef::Render(other_color),
                TargetRef::Render(selected_color),
            ],
            depth: None,
            mip: MIP,
            face: -1,
            slice: -1,
        },
        OffscreenWork::SetViewProjection {
            view: identity,
            projection: identity,
        },
        OffscreenWork::SetGlobal(WorldValue::Int("_Producer".into(), 17)),
        draw_mesh(material, 1, instances),
        OffscreenWork::SetGlobal(WorldValue::Int("_Producer".into(), 29)),
        OffscreenWork::SetGlobalKeyword {
            name: "OVERWRITE".into(),
            enabled: true,
        },
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value: [0.25, 0.5, 0.75, 1.0],
            depth_value: 1.0,
            stencil_value: 0,
        },
    ]
}

fn fixture(instances: u32) -> Fixture {
    let mut world = world();
    let auxiliary = texture(&mut world, 4, true);
    let other_color = texture(&mut world, 2, false);
    let selected_color = texture(&mut world, 2, false);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let shader = shader(&mut world, "SelectedColor");
    let material = material(&mut world, shader);
    for work in recorded_work(
        camera,
        auxiliary,
        other_color,
        selected_color,
        material,
        instances,
    ) {
        world.record_offscreen(work).unwrap();
    }
    let snapshot = snapshot(&mut world);
    let mut offered = available(&snapshot, 2, &[]);
    offered.meshes.insert(MESH);
    offered.sub_meshes.insert(MESH, vec![3]);
    Fixture {
        snapshot,
        available: offered,
        material,
        auxiliary: ids::render_texture(auxiliary),
        other_color: ids::render_texture(other_color),
        output: ColorOutput {
            slot: SLOT,
            texture: ids::render_texture(selected_color),
            mip: MIP,
        },
    }
}

impl Fixture {
    fn adapt(&self, authored_producer: Option<AuthoredProducerRequest>) -> Adapted {
        adapt(
            &self.snapshot,
            &self.available,
            &Settings {
                authored_producer,
                ..Settings::default()
            },
        )
    }

    fn request(&self, instances: u32) -> AuthoredProducerRequest {
        AuthoredProducerRequest {
            work_ordinal: DRAW_WORK,
            expected_work: draw_mesh(self.material, 1, instances),
            output: RequestedOutput::Color(self.output),
        }
    }

    fn expected_selection(&self) -> AuthoredProducer {
        AuthoredProducer {
            work_ordinal: DRAW_WORK,
            record_index: DRAW_RECORD,
            output: self.output,
        }
    }

    fn selection(&self) -> AuthoredProducer {
        self.adapt(Some(self.request(1)))
            .authored_producer
            .expect("did not honor selection opt-in")
            .expect("authored draw should map")
    }
}

#[test]
fn adapt_selects_the_authored_indexed_draw_before_the_overwrite() {
    let fixture = fixture(1);
    let ordinary = fixture.adapt(None);
    assert_eq!(ordinary.authored_producer, None);
    let adapted = fixture.adapt(Some(fixture.request(1)));
    assert_eq!(
        adapted.authored_producer,
        Some(Ok(fixture.expected_selection()))
    );
    assert!(adapted.report.skipped.is_empty());
    assert_eq!(fixture.snapshot.work.len(), CLEAR_WORK + 1);
    let expected = [
        "CameraRender",
        "Globals",
        "GenerateMips",
        "Draws",
        "Globals",
        "Clear",
    ];
    for result in [&ordinary, &adapted] {
        assert_eq!(
            result
                .frame
                .records
                .iter()
                .map(Record::kind)
                .collect::<Vec<_>>(),
            expected
        );
    }
    assert_selected_record(&adapted, &fixture);
}

fn assert_selected_record(adapted: &Adapted, fixture: &Fixture) {
    let [
        _,
        Record::Globals(before),
        Record::GenerateMips { texture },
        Record::Draws(list),
        Record::Globals(after),
        Record::Clear { target, clear },
    ] = adapted.frame.records.as_slice()
    else {
        panic!("a synthesized prefix, indexed draw and authored overwrite");
    };
    assert_eq!(
        before.values.values.get("_Producer"),
        Some(&PropertyValue::Int(17))
    );
    assert_eq!(
        after.values.values.get("_Producer"),
        Some(&PropertyValue::Int(29))
    );
    assert_eq!(after.keywords, ["OVERWRITE"]);
    assert_eq!(*texture, fixture.auxiliary);
    assert_eq!(list.target, *target);
    assert_eq!(
        target.colors,
        [
            Attachment {
                texture: fixture.other_color,
                mip: MIP
            },
            Attachment {
                texture: fixture.output.texture,
                mip: MIP
            },
        ]
    );
    assert_eq!(clear.color, Some([0.25, 0.5, 0.75, 1.0]));
    let [draw] = list.draws.as_slice() else {
        panic!("one explicit shader pass of one indexed mesh");
    };
    assert_eq!(draw.slot, 0);
    assert_eq!(draw.material, Some(ids::material(fixture.material)));
    assert_eq!(*draw.pass, PassSelector::Index(1));
    assert!(matches!(&draw.instances, Instances::Count(1)));
    assert_eq!(
        adapted.frame.renderers[&draw.renderer].mesh,
        ids::mesh(MESH)
    );
}

#[test]
fn adapt_refuses_a_different_command_at_the_requested_ordinal() {
    let fixture = fixture(1);
    for request in [
        AuthoredProducerRequest {
            expected_work: draw_mesh(fixture.material, 0, 1),
            ..fixture.request(1)
        },
        AuthoredProducerRequest {
            work_ordinal: CLEAR_WORK,
            ..fixture.request(1)
        },
    ] {
        assert_eq!(
            fixture.adapt(Some(request)).authored_producer,
            Some(Err(AdaptProducerError::WorkMismatch))
        );
    }
}

#[test]
fn adapt_refuses_a_missing_work_ordinal() {
    let fixture = fixture(1);
    let request = AuthoredProducerRequest {
        work_ordinal: fixture.snapshot.work.len(),
        ..fixture.request(1)
    };
    assert_eq!(
        fixture.adapt(Some(request)).authored_producer,
        Some(Err(AdaptProducerError::MissingWork))
    );
}

#[test]
fn adapt_refuses_state_and_empty_draws_even_with_a_later_clear() {
    let normal = fixture(1);
    let state = AuthoredProducerRequest {
        work_ordinal: VIEW_WORK,
        expected_work: normal.snapshot.work[VIEW_WORK].clone(),
        ..normal.request(1)
    };
    let adapted = normal.adapt(Some(state));
    assert_eq!(
        adapted.authored_producer,
        Some(Err(AdaptProducerError::NoColorWriter))
    );
    // A generated mip occupies this same numeric index in the adapted roster.
    assert!(matches!(
        adapted.frame.records[VIEW_WORK],
        Record::GenerateMips { .. }
    ));

    let empty = fixture(0);
    let adapted = empty.adapt(Some(empty.request(0)));
    assert_eq!(
        adapted.authored_producer,
        Some(Err(AdaptProducerError::NoColorWriter))
    );
    assert!(matches!(
        adapted.frame.records.as_slice(),
        [.., Record::Clear { .. }, Record::GenerateMips { texture }] if *texture == empty.auxiliary
    ));
    assert!(
        !adapted
            .frame
            .records
            .iter()
            .any(|record| matches!(record, Record::Draws(_)))
    );
}

#[test]
fn adapt_never_attributes_generated_mips_or_a_different_slot_to_the_draw() {
    let fixture = fixture(1);
    for output in [
        ColorOutput {
            slot: 0,
            texture: fixture.auxiliary,
            mip: MIP,
        },
        ColorOutput {
            slot: 0,
            ..fixture.output
        },
        ColorOutput {
            mip: 0,
            ..fixture.output
        },
    ] {
        let adapted = fixture.adapt(Some(AuthoredProducerRequest {
            output: RequestedOutput::Color(output),
            ..fixture.request(1)
        }));
        assert_eq!(
            adapted.authored_producer,
            Some(Err(AdaptProducerError::OutputMismatch)),
            "{output:?}"
        );
        assert!(
            matches!(&adapted.frame.records[GENERATED_RECORD], Record::GenerateMips { texture } if *texture == fixture.auxiliary)
        );
    }
}

#[test]
fn adapt_refuses_resolve_for_direct_play_work() {
    let fixture = fixture(1);
    let request = AuthoredProducerRequest {
        output: RequestedOutput::Resolve(fixture.output),
        ..fixture.request(1)
    };
    assert_eq!(
        fixture.adapt(Some(request)).authored_producer,
        Some(Err(AdaptProducerError::UnsupportedResolve))
    );
}

fn color_cell(texture: TextureId, backing: Backing, version: u32) -> ColorCell {
    ColorCell {
        texture,
        backing,
        mip: MIP,
        layer: 0,
        aspect: wgpu::TextureAspect::All,
        version,
    }
}

fn operation_id(name: &'static str, occurrence: u32) -> RasterId {
    RasterId::new(StageId::new(name, 0), occurrence)
}

fn raster_fact(fixture: &Fixture, is_draw: bool) -> OperationFact {
    let (id, record_index, version, draw_count) = if is_draw {
        (operation_id("offscreen list", 3), DRAW_RECORD, 1, 1)
    } else {
        (operation_id("offscreen clear", 5), CLEAR_RECORD, 2, 0)
    };
    let slot = |texture, backing| {
        Some(ColorSlotFact {
            cell: color_cell(texture, backing, version),
            store: wgpu::StoreOp::Store,
            clears: !is_draw,
            draw_writes: is_draw,
            resolve: None,
        })
    };
    OperationFact {
        id,
        source_record: Some(record_index),
        work: OperationWork::Draws {
            draw_count,
            colors: vec![
                slot(
                    fixture.other_color,
                    Backing {
                        allocation_id: 40,
                        generation: 7,
                    },
                ),
                slot(fixture.output.texture, BACKING),
            ],
        },
    }
}

// The real projection reads typed operations and checked views, which need a device. These facts
// exercise its pure consumer with the matching record origins and no packet or hardware stand-in.
fn facts(fixture: &Fixture) -> Vec<OperationFact> {
    let other = |id, source_record| OperationFact {
        id,
        source_record,
        work: OperationWork::Other,
    };
    let mut facts = vec![
        other(operation_id("offscreen constants", 0), None),
        other(operation_id("offscreen camera", 0), Some(0)),
    ];
    facts.extend((1..=3).map(|mip| {
        other(
            RasterId::new(StageId::new("offscreen mips", mip), mip),
            None,
        )
    }));
    facts.push(raster_fact(fixture, true));
    facts.push(raster_fact(fixture, false));
    facts
}

fn selected_slot(work: &mut OperationWork) -> &mut ColorSlotFact {
    let OperationWork::Draws { colors, .. } = work else {
        panic!("expected an indexed raster slot");
    };
    colors[SLOT].as_mut().unwrap()
}

#[test]
fn resolver_keeps_the_selected_typed_position_id_and_v1_before_v2() {
    let fixture = fixture(1);
    let selected = fixture.selection();
    let mut operations = facts(&fixture);
    let resolved = resolve_authored_producer(&selected, BACKING, &operations).unwrap();
    assert_eq!(
        resolved,
        ResolvedProducer {
            operation_index: DRAW_OP,
            id: operation_id("offscreen list", 3),
            cell: color_cell(fixture.output.texture, BACKING, 1),
        }
    );
    assert_ne!(resolved.operation_index, selected.record_index);
    assert_ne!(resolved.operation_index, selected.work_ordinal);
    let overwrite = &mut operations[resolved.operation_index + 1];
    assert_eq!(overwrite.id, operation_id("offscreen clear", 5));
    assert_eq!(overwrite.source_record, Some(CLEAR_RECORD));
    assert_eq!(
        selected_slot(&mut overwrite.work).cell,
        ColorCell {
            version: 2,
            ..resolved.cell
        }
    );

    // A typed ID is returned as carried by the selected operation, independent of position and
    // source index. An operation with the old ID elsewhere cannot change the answer.
    operations[DRAW_OP - 1].id = resolved.id;
    let id = operation_id("distinct draw identity", 23);
    operations[DRAW_OP].id = id;
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Ok(ResolvedProducer { id, ..resolved })
    );
}

#[test]
fn resolver_refuses_missing_and_ambiguous_authored_sources() {
    let fixture = fixture(1);
    let selected = fixture.expected_selection();
    let mut operations = facts(&fixture);
    // Even exact ID and cell are insufficient without the original record index.
    for source_record in [None, Some(DRAW_WORK)] {
        operations[DRAW_OP].source_record = source_record;
        assert_eq!(
            resolve_authored_producer(&selected, BACKING, &operations),
            Err(ResolveProducerError::MissingSource)
        );
    }
    operations[DRAW_OP].source_record = Some(DRAW_RECORD);
    operations[CLEAR_OP].source_record = Some(DRAW_RECORD);
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::AmbiguousSource)
    );
}

#[test]
fn resolver_rejects_the_wrong_slot_or_cell() {
    let fixture = fixture(1);
    let selected = fixture.expected_selection();
    let mut operations = facts(&fixture);
    let OperationWork::Draws { colors, .. } = &mut operations[DRAW_OP].work else {
        panic!("expected a typed draw");
    };
    // Keep the exact cell in the pass but move it to the wrong output location.
    colors.swap(0, SLOT);
    colors[SLOT] = None;
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::WrongOutput)
    );

    let cell = color_cell(fixture.output.texture, BACKING, 1);
    for wrong in [
        ColorCell {
            texture: fixture.other_color,
            ..cell
        },
        ColorCell { mip: 0, ..cell },
        ColorCell { layer: 1, ..cell },
        ColorCell {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..cell
        },
    ] {
        let mut operations = facts(&fixture);
        selected_slot(&mut operations[DRAW_OP].work).cell = wrong;
        assert_eq!(
            resolve_authored_producer(&selected, BACKING, &operations),
            Err(ResolveProducerError::WrongOutput),
            "{wrong:?}"
        );
    }
}

#[test]
fn resolver_rejects_the_wrong_allocation_or_generation() {
    let fixture = fixture(1);
    let selected = fixture.expected_selection();
    for backing in [
        Backing {
            allocation_id: 52,
            ..BACKING
        },
        Backing {
            generation: 8,
            ..BACKING
        },
    ] {
        let mut operations = facts(&fixture);
        selected_slot(&mut operations[DRAW_OP].work).cell.backing = backing;
        assert_eq!(
            resolve_authored_producer(&selected, BACKING, &operations),
            Err(ResolveProducerError::WrongBacking),
            "{backing:?}"
        );
    }
}

#[test]
fn resolver_rejects_discard_empty_draw_and_unwritten_slot() {
    let fixture = fixture(1);
    let selected = fixture.expected_selection();
    let mut operations = facts(&fixture);
    selected_slot(&mut operations[DRAW_OP].work).store = wgpu::StoreOp::Discard;
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::Discarded)
    );

    let mut operations = facts(&fixture);
    let OperationWork::Draws { draw_count, colors } = &mut operations[DRAW_OP].work else {
        panic!("expected a typed draw");
    };
    let slot = colors[SLOT].as_mut().unwrap();
    slot.draw_writes = false;
    let mut empty_color_slots = colors.clone();
    for color in empty_color_slots.iter_mut().flatten() {
        color.clears = true;
        color.draw_writes = false;
    }
    assert_eq!(*draw_count, 1);
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::NoColorWrite)
    );

    operations[DRAW_OP].work = OperationWork::Draws {
        draw_count: 0,
        colors: empty_color_slots,
    };
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::NoColorWrite)
    );
}

#[test]
fn resolver_rejects_standalone_and_attachment_resolve_as_direct_color() {
    let fixture = fixture(1);
    let selected = fixture.expected_selection();
    let mut operations = facts(&fixture);
    let slot = selected_slot(&mut operations[DRAW_OP].work);
    let destination = slot.cell;
    let source = color_cell(
        fixture.other_color,
        Backing {
            allocation_id: 90,
            generation: 3,
        },
        1,
    );
    slot.cell = source;
    slot.resolve = Some(destination);
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::UnsupportedResolve)
    );

    operations[DRAW_OP].work = OperationWork::Resolve {
        source,
        destination,
    };
    assert_eq!(
        resolve_authored_producer(&selected, BACKING, &operations),
        Err(ResolveProducerError::UnsupportedResolve)
    );
}
