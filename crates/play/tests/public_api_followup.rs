#![cfg(feature = "test-support")]

use worldrunner_play::{AdaptProducerError, AuthoredProducerRequest, RequestedOutput};
use worldrunner_render_program::{ids::TextureId, unity::offscreen::producer::ColorOutput};
use worldrunner_world_simulation::graphics::OffscreenWork;

#[test]
fn downstream_request_uses_the_public_play_types() {
    let request = AuthoredProducerRequest {
        work_ordinal: 3,
        expected_work: OffscreenWork::DisableScissor,
        output: RequestedOutput::Color(ColorOutput {
            slot: 1,
            texture: TextureId(17),
            mip: 0,
        }),
    };
    let refusal: AdaptProducerError = AdaptProducerError::WorkMismatch;

    let _ = (request, refusal);
}

#[test]
fn paired_diagnostic_rejects_an_unrequested_frame_before_starting_play() {
    use worldrunner_disunity_runtime::ManagedHostConfig;
    use worldrunner_play::{
        GpuLaunch, PlayError, PlayerWindow, PreparedPlayer,
        play_player_windowless_paired_diagnostic,
    };

    let prepared = PreparedPlayer {
        config: ManagedHostConfig {
            runtime_config: "unused.runtimeconfig.json".into(),
            assembly: "unused.dll".into(),
            bridge_type: "Unused".into(),
        },
        request: "unused.fixture".into(),
        data: "unused".into(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    let window = PlayerWindow {
        title: "selected capture".into(),
        size: [2, 1],
        fixed_dt: None,
        max_frames: Some(2),
        capture_frames: [0].into(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    };
    let result = play_player_windowless_paired_diagnostic(&prepared, &window, 1, [[0, 0], [1, 0]]);
    let Err(PlayError::Invalid(reason)) = result else {
        panic!("the window plays frame 1 but only captures frame 0");
    };
    assert!(reason.contains("terminal frame 1"), "{reason}");
    assert!(reason.contains("captured frames"), "{reason}");
}
