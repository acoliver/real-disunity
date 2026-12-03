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
