use super::*;
use worldrunner_render_plan::{SceneWaterSeedCoordinates, SceneWaterSeedSampling};

#[test]
fn vertex_seed_stage_requires_flow_and_preserves_fragment_defaults() {
    assert_eq!(
        SceneWaterSeedSampling::default(),
        SceneWaterSeedSampling::Fragment
    );
    let mut body = settings();
    assert_eq!(
        body.material.flow_seed_sampling,
        SceneWaterSeedSampling::Fragment
    );
    body.material.flow_seed_sampling = SceneWaterSeedSampling::Vertex;
    assert!(body.validate().is_err());
    body.material.flow = Some(worldrunner_render_plan::TextureHandle::from_raw(0));
    assert!(body.validate().is_ok());
    let frame = FrameUniform::new(&fixture_view(), None).unwrap();
    let vertex = uniform_data(&frame, 0.5, &body);
    body.material.flow_seed_sampling = SceneWaterSeedSampling::Fragment;
    assert_eq!(vertex, uniform_data(&frame, 0.5, &body));
    for mode in [
        SceneWaterSeedCoordinates::Repeat,
        SceneWaterSeedCoordinates::EndpointClamped,
    ] {
        let mut body = seed_tests::body(mode);
        let fragment = geometry::allocation_sizes(&body);
        body.material.flow_seed_sampling = SceneWaterSeedSampling::Vertex;
        assert_eq!(geometry::allocation_sizes(&body), fragment);
        assert!(body.validate().is_ok());
    }
}
