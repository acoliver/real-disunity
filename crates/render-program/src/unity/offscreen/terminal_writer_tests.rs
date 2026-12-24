//! Which operation wrote a texture cell last, as an admitted packet reports it.
use super::*;

fn build(rig: &mut Rig, frame: &OffscreenFrame, expected: &str) -> OffscreenOperations {
    rig.state
        .build(&mut rig.runtime, &rig.arena, frame)
        .expect(expected)
}

fn written_texture(
    operations: &OffscreenOperations,
    texture: TextureId,
    expected: &str,
) -> wgpu::Texture {
    operations
        .tracker
        .primary_texture(texture)
        .expect(expected)
        .clone()
}

#[test]
fn admitted_export_and_texture_writer_follow_final_access_after_decoy() {
    let mut rig = Rig::new();
    let frame = rig.authority.begin(&rig.device).expect("admission frame");
    let resource = ResourceRef::new("screen");
    let mut operations = build(
        &mut rig,
        &clear_other_then_copy_to_screen_frame(),
        "ordinary clear and copy build",
    );
    let texture = written_texture(&operations, SCREEN, "screen texture");
    let other_texture = written_texture(&operations, OTHER, "other texture");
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

pub(super) fn color_then_depth_clear_frame() -> OffscreenFrame {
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
    let operations = build(
        &mut rig,
        &color_then_depth_clear_frame(),
        "color and depth clears build",
    );
    assert_eq!(operations.operations().len(), 2);
    let texture = written_texture(&operations, SCREEN, "screen texture");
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
    let mut operations = build(
        &mut rig,
        &repeated_screen_clear_frame(),
        "two writes to the same cell build",
    );
    let texture = written_texture(&operations, SCREEN, "screen texture");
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
    let mut operations = build(
        &mut rig,
        &clear_other_then_copy_to_screen_frame(),
        "ordinary clear and copy build",
    );
    let texture = written_texture(&operations, SCREEN, "screen texture");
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
