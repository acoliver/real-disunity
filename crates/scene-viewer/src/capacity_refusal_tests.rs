use super::ViewerError;
use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};

fn refusal(
    cause: Option<worldrunner_render_gpu::configuration::DriverAllocationError>,
) -> MemoryRefusal {
    MemoryRefusal {
        owner: "shadow map".into(),
        class: ResourceClass::Texture,
        bytes: 16,
        free: 8,
        cause,
    }
}

#[test]
fn shadow_memory_capacity_refusal_is_reported() {
    let error = ViewerError::Shadow(worldrunner_render_scene::shadows::ShadowError::Memory(
        refusal(None),
    ));
    assert_eq!(error.capacity_refusal(), Some((16, 8)));
}

#[test]
fn shadow_memory_device_failure_is_not_a_capacity_refusal() {
    let error = ViewerError::Shadow(worldrunner_render_scene::shadows::ShadowError::Memory(
        refusal(Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device rejected allocation".into(),
            ),
        )),
    ));
    assert_eq!(error.capacity_refusal(), None);
}

#[test]
fn non_memory_shadow_error_is_not_a_capacity_refusal() {
    let error =
        ViewerError::Shadow(worldrunner_render_scene::shadows::ShadowError::InvalidSettings);
    assert_eq!(error.capacity_refusal(), None);
}

fn nested(
    cause: fn() -> Option<worldrunner_render_gpu::configuration::DriverAllocationError>,
) -> Vec<ViewerError> {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    use worldrunner_render_post::{FrameError, PostError};
    use worldrunner_render_scene::{
        draw::DrawError, offscreen::OffscreenError, shadows::ShadowError,
    };
    let refusal = || refusal(cause());
    vec![
        ViewerError::Shadow(ShadowError::Draw(DrawError::Memory(refusal()))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::TerrainPages(
            ConfigurationError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::LayeredGpu(
            worldrunner_render_scene::terrain::pages::layered_gpu::LayeredGpuError::Memory(
                refusal(),
            ),
        ))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::LayeredGpu(
            worldrunner_render_scene::terrain::pages::layered_gpu::LayeredGpuError::Upload(
                worldrunner_render_gpu::texture::UploadError::Memory(refusal()),
            ),
        ))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::LayeredGpu(
            worldrunner_render_scene::terrain::pages::layered_gpu::LayeredGpuError::Contract(
                worldrunner_render_post::contracts::ContractError::Memory(refusal()),
            ),
        ))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::Atmosphere(
            worldrunner_render_scene::sky::preparation::PreparationError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Draw(DrawError::Upload(
            worldrunner_render_gpu::texture::UploadError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Post(PostError::Memory(refusal()))),
        ViewerError::Shadow(ShadowError::Schedule(FrameError::Memory(refusal()))),
        ViewerError::Shadow(ShadowError::DepthMap(refusal().into())),
        ViewerError::Shadow(ShadowError::Schedule(FrameError::ResourceContract(
            worldrunner_render_post::contracts::ContractError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Offscreen(OffscreenError::Draw(
            DrawError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Offscreen(OffscreenError::Draw(
            DrawError::TerrainPages(ConfigurationError::Memory(refusal())),
        ))),
        ViewerError::Shadow(ShadowError::Offscreen(OffscreenError::Post(
            PostError::Memory(refusal()),
        ))),
        ViewerError::Shadow(ShadowError::Offscreen(OffscreenError::Output(
            worldrunner_render_post::ReadbackError::Config(PostError::Memory(refusal())),
        ))),
        ViewerError::Schedule(FrameError::Memory(refusal())),
        ViewerError::Configuration(ConfigurationError::Allocation(PostError::Memory(refusal()))),
        ViewerError::Configuration(ConfigurationError::Allocation(PostError::Frame(
            FrameError::Memory(refusal()),
        ))),
    ]
}

#[test]
fn nested_memory_refusals_are_capacity_refusals_unless_the_device_failed() {
    for error in nested(|| None) {
        assert_eq!(error.capacity_refusal(), Some((16, 8)), "{error:?}");
    }
    for error in nested(|| {
        Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device lost".into(),
            ),
        )
    }) {
        assert_eq!(error.capacity_refusal(), None, "{error:?}");
    }
}
