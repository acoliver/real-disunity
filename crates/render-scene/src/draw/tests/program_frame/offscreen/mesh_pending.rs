use super::super::rig::Fixture;
use super::{Player, frame, player, timed};
use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::MeshId;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::synthetic::shaders::quad;

fn upload(player: &mut Player, depth: f32) {
    player
        .state
        .set_mesh(&mut player.runtime, MeshId(1), &quad(depth))
        .unwrap();
}

fn mesh_uploads(player: &mut Player, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    player
        .state
        .build(&mut player.runtime, &player.arena, frame)
        .unwrap()
        .operations()
        .iter()
        .filter_map(|operation| match &operation.work {
            TypedWork::Upload { bytes, .. }
                if operation.id.stage.name == "offscreen mesh upload" =>
            {
                Some(bytes.clone())
            }
            _ => None,
        })
        .collect()
}

fn submit(fixture: &mut Fixture, player: &mut Player, frame: &OffscreenFrame) {
    let authority = fixture.context.submission().clone();
    let operations = player
        .state
        .build(&mut player.runtime, &player.arena, frame)
        .unwrap();
    let mut recording = authority.begin(fixture.context.device()).unwrap();
    fixture
        .gpu
        .offer_program_entries(operations.admit(&recording).unwrap());
    fixture.encode(&mut recording).unwrap();
    recording.finish().submit().unwrap().index().unwrap();
}

fn mesh_bytes(
    operations: &worldrunner_render_program::unity::offscreen::OffscreenOperations,
) -> Vec<u8> {
    operations
        .operations()
        .iter()
        .find_map(|operation| match &operation.work {
            TypedWork::Upload { bytes, .. }
                if operation.id.stage.name == "offscreen mesh upload" =>
            {
                Some(bytes.clone())
            }
            _ => None,
        })
        .unwrap()
}

fn cancel_offer(fixture: &mut Fixture, player: &mut Player, frame: &OffscreenFrame) {
    let operations = player
        .state
        .build(&mut player.runtime, &player.arena, frame)
        .unwrap();
    let mut recording = fixture
        .context
        .submission()
        .begin(fixture.context.device())
        .unwrap();
    fixture
        .gpu
        .offer_program_entries(operations.admit(&recording).unwrap());
    fixture.encode(&mut recording).unwrap();
    recording.finish().cancel();
}

fn replace_offers(
    fixture: &mut Fixture,
    player: &mut Player,
    frame: &OffscreenFrame,
) -> (Vec<u8>, Vec<u8>) {
    let replaced = player
        .state
        .build(&mut player.runtime, &player.arena, frame)
        .unwrap();
    let replaced_bytes = mesh_bytes(&replaced);
    upload(player, 0.4);
    let latest = player
        .state
        .build(&mut player.runtime, &player.arena, frame)
        .unwrap();
    let latest_bytes = mesh_bytes(&latest);
    let mut recording = fixture
        .context
        .submission()
        .begin(fixture.context.device())
        .unwrap();
    fixture
        .gpu
        .offer_program_entries(replaced.admit(&recording).unwrap());
    fixture
        .gpu
        .offer_program_entries(latest.admit(&recording).unwrap());
    fixture.encode(&mut recording).unwrap();
    recording.finish().submit().unwrap().index().unwrap();
    (replaced_bytes, latest_bytes)
}

#[test]
fn cancelled_and_replaced_compositor_packets_keep_the_latest_mesh_write() {
    let mut fixture = timed();
    let mut player = player(&mut fixture);
    let changed = frame();
    upload(&mut player, 0.2);
    cancel_offer(&mut fixture, &mut player, &changed);
    assert_eq!(mesh_uploads(&mut player, &changed).len(), 1);

    upload(&mut player, 0.3);
    let (replaced_bytes, latest_bytes) = replace_offers(&mut fixture, &mut player, &changed);
    assert_ne!(
        replaced_bytes, latest_bytes,
        "replacement holds the last bytes"
    );
    assert!(mesh_uploads(&mut player, &changed).is_empty());
}

#[test]
fn submitted_compositor_packet_clears_its_mesh_write() {
    let mut fixture = timed();
    let mut player = player(&mut fixture);
    let changed = frame();
    upload(&mut player, 0.2);
    assert_eq!(mesh_uploads(&mut player, &changed).len(), 1);
    submit(&mut fixture, &mut player, &changed);
    assert!(mesh_uploads(&mut player, &changed).is_empty());
}
