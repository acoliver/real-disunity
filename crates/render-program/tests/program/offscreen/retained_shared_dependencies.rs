//! A retained list whose passes share one (renderer, slot, material override) key is replayed
//! only while every external dependency of the whole list is unchanged, including the textures
//! that only a later pass of the key reads and only the slot-1 or the overriding draw reads.
//! Each change below touches exactly one cause: the storage of one source texture, or one draw's
//! texture id, with every other input left as the warmed build left it. A change rebuilds the
//! list and uploads exactly what a fresh rig's cold build uploads for the changed frame.

use std::sync::Arc;

use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::unity::offscreen::frame::{
    Attachment, Attachments, Clear, DrawList, DrawRaster, Instances, ListDraw, Mesh,
    OffscreenFrame, Record, SubMesh,
};
use worldrunner_render_program::unity::offscreen::{ListDraws, OffscreenOperations};
use worldrunner_render_program::unity::shader::PassSelector;
use worldrunner_render_program::unity::synthetic::shaders::quad;

use super::super::camera::{TARGET, alpha};
use super::super::rig::{Rig, layer, source};
use super::{halves, noop, put_albedo};

/// The texture the earlier pass of the shared key reads, and the material albedo every draw of
/// the renderer samples.
const FIRST: TextureId = TextureId(12);
/// The albedo only the later pass of the shared key reads. Its storage is the case A change.
const SECOND: TextureId = TextureId(13);
/// The albedo only the overriding draw (material 3) reads. Its storage is the case D change.
const THIRD: TextureId = TextureId(14);
/// The albedo only the slot-1 draw reads. Its storage is the case C change.
const FOURTH: TextureId = TextureId(15);
const PLACE: [f32; 4] = [1.0, 1.0, 0.0, 0.0];
/// The later pass of the shared key, the pass that samples the albedo.
const GAMMA: PassSelector = PassSelector::Index(1);

/// A draw of renderer `renderer`, `slot` of its mesh, whose per-draw layer reads the albedo
/// `albedo` and places the quad over the whole target.
fn draw(renderer: RendererId, slot: usize, albedo: TextureId, pass: PassSelector) -> ListDraw {
    let mut per_draw = layer(&[("_Place", PLACE)]);
    per_draw.textures.insert(
        "_Albedo".to_owned(),
        TextureInput {
            texture: albedo,
            sampler: None,
        },
    );
    ListDraw {
        renderer,
        slot,
        material: None,
        pass,
        instances: Instances::Count(1),
        per_draw,
    }
}

/// The one list of the frame: an overriding draw of material 3 reading THIRD, the earlier pass
/// of the shared key (renderer 1, slot 0, no override) reading FIRST, the later pass of the
/// shared key reading SECOND, and the slot-1 pass of the two slot mesh reading FOURTH. Only the
/// later pass samples `_Albedo`, so only it and the slot-1 and overriding draws are drawn.
fn shared_list() -> Record {
    let target = Attachments::single(
        Some(Attachment {
            texture: TARGET,
            mip: 0,
        }),
        None,
    );
    Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target,
        raster: DrawRaster::default(),
        values: Arc::new(PropertyLayer::default()),
        front_face: wgpu::FrontFace::Cw,
        draws: vec![
            ListDraw {
                material: Some(MaterialId(3)),
                ..draw(RendererId(1), 0, THIRD, GAMMA)
            },
            draw(RendererId(1), 0, FIRST, alpha()),
            draw(RendererId(1), 0, SECOND, GAMMA),
            draw(RendererId(1), 1, FOURTH, GAMMA),
        ],
    }))
}

fn clear() -> Record {
    Record::Clear {
        target: Attachments::single(
            Some(Attachment {
                texture: TARGET,
                mip: 0,
            }),
            None,
        ),
        clear: Clear {
            color: Some([0.0, 0.0, 0.0, 0.0]),
            depth: None,
            stencil: None,
        },
    }
}

/// The fixture's quad as two sub-mesh slots, so that a list draws slot 1 of the fixture mesh.
fn two_slot_mesh() -> Mesh {
    let sub = SubMesh {
        first: 0,
        count: 6,
        base_vertex: 0,
    };
    Mesh {
        sub_meshes: vec![sub, sub],
        ..quad(0.5)
    }
}

/// The fixture: renderer 1 on the two slot mesh, materials 1 and 3 sampling `_Albedo`, and the
/// shared list after a clear of the target.
fn shared_frame(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = halves(rig, 0);
    frame.renderers.get_mut(&RendererId(1)).unwrap().mesh = MeshId(5);
    let mut over = frame.materials[&MaterialId(1)].clone();
    over.properties = PropertyLayer::default();
    frame.materials.insert(MaterialId(3), over);
    for id in [MaterialId(1), MaterialId(3)] {
        frame
            .materials
            .get_mut(&id)
            .unwrap()
            .properties
            .textures
            .insert(
                "_Albedo".to_owned(),
                TextureInput {
                    texture: FIRST,
                    sampler: None,
                },
            );
    }
    for id in [FIRST, SECOND, THIRD, FOURTH] {
        rig.state
            .set_texture(&mut rig.runtime, &source(id.0, [1, 1], vec![255; 4]))
            .unwrap();
    }
    put_albedo(rig, 255);
    rig.state
        .set_mesh(&mut rig.runtime, MeshId(5), &two_slot_mesh())
        .unwrap();
    frame.records = vec![clear(), shared_list()];
    frame
}

/// What one build did: the lists it built and replayed, its uploads and the reports of the list.
#[derive(Debug, PartialEq)]
struct Build {
    built: u64,
    replayed: u64,
    uploads: Vec<Vec<u8>>,
    lists: Vec<ListDraws>,
}

fn build(rig: &mut Rig, frame: &OffscreenFrame) -> Build {
    let before = rig.runtime.stats();
    let operations = rig.build(frame).unwrap();
    let stats = rig.runtime.stats();
    let build = Build {
        built: stats.lists_built - before.lists_built,
        replayed: stats.lists_replayed - before.lists_replayed,
        uploads: upload_bytes(&operations),
        lists: operations.list_draws(),
    };
    drop(operations);
    build
}

fn upload_bytes(operations: &OffscreenOperations) -> Vec<Vec<u8>> {
    operations
        .operations()
        .iter()
        .filter_map(|op| match &op.work {
            TypedWork::Upload { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

/// The one list report the fixture's frame makes: the three drawn passes and no draw left out.
fn list_report() -> ListDraws {
    ListDraws {
        target: TARGET,
        drawn: 3,
        unmatched: 0,
        missing_texture: 0,
        missing_channel: 0,
        feedback_loop: 0,
    }
}

/// Warms a rig with the frame: the cold build plans the one list and the unchanged build replays
/// it with the same uploads.
fn warmed(rig: &mut Rig, frame: &OffscreenFrame) {
    let cold = build(rig, frame);
    assert_eq!((cold.built, cold.replayed), (1, 0), "{cold:?}");
    assert_eq!(cold.lists, vec![list_report()], "{cold:?}");
    let replayed = build(rig, frame);
    assert_eq!((replayed.built, replayed.replayed), (0, 1), "{replayed:?}");
    assert_eq!(replayed.uploads, cold.uploads, "{replayed:?}");
}

/// Warms a rig, applies `changed` to the frame and the rig and builds again: the changed build
/// plans the one list again, replays none, and uploads exactly what a fresh rig uploads for the
/// changed frame.
fn changes(changed: impl Fn(&mut Rig, &mut OffscreenFrame)) {
    let mut rig = noop();
    let mut frame = shared_frame(&mut rig);
    warmed(&mut rig, &frame);
    let mut fresh = noop();
    let mut cold_frame = shared_frame(&mut fresh);
    changed(&mut rig, &mut frame);
    changed(&mut fresh, &mut cold_frame);
    let warm = build(&mut rig, &frame);
    assert_eq!((warm.built, warm.replayed), (1, 0), "{warm:?}");
    assert_eq!(warm.lists, vec![list_report()], "{warm:?}");
    let expected = upload_bytes(&fresh.build(&cold_frame).unwrap());
    assert_eq!(
        warm.uploads, expected,
        "the rebuilt list matches the cold build"
    );
}

/// Re-uploads the source texture `id` with a new size and content, leaving the frame's list
/// record with the same Arc it warmed under, so only the texture's storage changed.
fn reupload(rig: &mut Rig, id: TextureId) {
    rig.state
        .set_texture(
            &mut rig.runtime,
            &source(id.0, [2, 1], vec![255, 255, 255, 255, 128, 255, 255, 255]),
        )
        .unwrap();
}

/// Re-upload only SECOND's storage: the albedo only the later pass of the shared key reads. The
/// list record keeps its Arc, so the identity hit is all the stamp has and the later draw's
/// texture must still invalidate the replay.
#[test]
fn a_later_pass_storage_change_rebuilds_the_shared_key_list() {
    changes(|rig, _| reupload(rig, SECOND));
}

/// Change only the later pass's per-draw texture id from SECOND to FIRST, with every storage
/// unchanged: the record is edited in place, so the identity hit fails and the replay must go.
#[test]
fn a_later_pass_texture_id_change_rebuilds_the_shared_key_list() {
    changes(|_, frame| {
        let Record::Draws(list) = &mut frame.records[1] else {
            unreachable!("the second record is the list")
        };
        Arc::make_mut(list).draws[2]
            .per_draw
            .textures
            .get_mut("_Albedo")
            .unwrap()
            .texture = FIRST;
    });
}

/// Re-upload only FOURTH: the albedo only the slot-1 draw reads, of a key no other pass shares.
#[test]
fn a_second_slot_storage_change_rebuilds_the_shared_key_list() {
    changes(|rig, _| reupload(rig, FOURTH));
}

/// Re-upload only THIRD: the albedo only the material-3 override draw reads, of a key of its own.
#[test]
fn an_override_storage_change_rebuilds_the_shared_key_list() {
    changes(|rig, _| reupload(rig, THIRD));
}
