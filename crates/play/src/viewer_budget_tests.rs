//! The viewer's budget refusal names the actual limit and required bytes, not a generic failure.

use super::{PlayError, viewer_budget_error};
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_scene_viewer::ViewerError;

#[test]
fn a_budget_refusal_names_the_budget_and_the_required_bytes() {
    let error = ViewerError::Configuration(ConfigurationError::Budget {
        required: 1_234_567_890,
        budget: 1_073_741_824,
    });
    let described = viewer_budget_error("the lighting update", &error);
    let text = described.to_string();
    assert!(
        text.contains("1,234,567,890") || text.contains("1234567890"),
        "names the required bytes: {text}"
    );
    assert!(
        text.contains("1,073,741,824") || text.contains("1073741824"),
        "names the budget: {text}"
    );
}

#[test]
fn census_capacity_refusal_reports_bytes_free_and_required() {
    use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
    let census = MemoryCensus::new();
    census.set_capacity(9);
    let refusal = census
        .admits(ResourceClass::Mesh, "settings test", 10)
        .unwrap_err();
    let error = ViewerError::Configuration(ConfigurationError::Memory(refusal));
    let message = viewer_budget_error("the lighting update", &error).to_string();
    assert!(
        message.contains("10") && message.contains("9 bytes free"),
        "{message}"
    );
}

#[test]
fn census_device_cause_is_not_reported_as_capacity() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let error = ViewerError::Configuration(ConfigurationError::Memory(MemoryRefusal {
        owner: "settings test".into(),
        class: ResourceClass::Mesh,
        bytes: 10,
        free: 9,
        cause: Some(std::io::Error::other("device lost")),
    }));
    let message = viewer_budget_error("the lighting update", &error).to_string();
    assert!(message.contains("needs 10 bytes"), "{message}");
    assert!(!message.contains("viewer has 9 bytes free"), "{message}");
}

#[test]
fn a_non_budget_configuration_error_is_returned_as_is() {
    let error = ViewerError::Configuration(ConfigurationError::TextureArrayLayers {
        required: 2048,
        available: 1024,
    });
    let described = viewer_budget_error("the camera update", &error);
    match described {
        PlayError::Invalid(message) => {
            assert!(
                message.contains("texture array requires"),
                "keeps the typed cause: {message}"
            );
        }
        _ => panic!("expected PlayError::Invalid"),
    }
}

#[test]
fn the_error_names_the_what_before_the_cause() {
    let error = ViewerError::Configuration(ConfigurationError::Budget {
        required: 2_000_000_000,
        budget: 1_500_000_000,
    });
    let described = viewer_budget_error("the lighting update", &error);
    let text = described.to_string();
    assert!(
        text.starts_with("the lighting update:"),
        "names what was refused first: {text}"
    );
}
