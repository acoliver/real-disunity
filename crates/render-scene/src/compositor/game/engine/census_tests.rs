use super::{EngineConstants, EnginePlaceholder};
use crate::device::GpuContext;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_post::FrameError;
use worldrunner_render_program::binding::EngineSemantic;

fn semantic() -> EngineSemantic {
    EngineSemantic::named("test.engine.placeholder")
}

fn refused_placeholder(which: EnginePlaceholder, owner: &str, bytes: u64) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let authority = context.submission();
    authority.census().set_capacity(1);
    let engine = EngineConstants::new(context.device(), authority);

    let refused = engine.placeholder(semantic(), which);
    assert!(matches!(
        refused,
        Err(FrameError::Memory(refusal))
            if refusal.owner == owner
                && refusal.class == ResourceClass::Texture
                && refusal.bytes == bytes
                && refusal.free == 1
    ));

    authority.census().set_capacity(bytes);
    assert!(engine.placeholder(semantic(), which).is_ok());
    assert!(
        authority
            .census()
            .snapshot()
            .owners()
            .contains(&(owner.to_owned(), bytes))
    );
}

#[test]
fn a_refused_white_placeholder_is_made_once_it_fits() {
    refused_placeholder(EnginePlaceholder::White, "placeholder", 4);
}

#[test]
fn a_refused_black_placeholder_is_made_once_it_fits() {
    refused_placeholder(EnginePlaceholder::Black, "engine placeholder", 4);
}

#[test]
fn a_refused_volume_placeholder_is_made_once_it_fits() {
    refused_placeholder(EnginePlaceholder::ZeroRg8Volume, "engine placeholder", 2);
}
