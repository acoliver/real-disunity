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
    let described = viewer_budget_error("the lighting update", error);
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
fn a_non_budget_configuration_error_is_returned_as_is() {
    let error = ViewerError::Configuration(ConfigurationError::TextureArrayLayers {
        required: 2048,
        available: 1024,
    });
    let described = viewer_budget_error("the camera update", error);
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
fn a_driver_error_is_not_a_budget_refusal() {
    let error = ViewerError::Driver("invalid scene".to_string());
    let described = viewer_budget_error("the scene update", error);
    match described {
        PlayError::Invalid(message) => {
            assert!(
                message.contains("invalid scene"),
                "keeps the driver's message: {message}"
            );
        }
        _ => panic!("expected PlayError::Invalid"),
    }
}

#[test]
fn an_initial_content_error_keeps_its_message() {
    let error = ViewerError::InitialContent("resource missing".to_string());
    let described = viewer_budget_error("the initial scene", error);
    match described {
        PlayError::Invalid(message) => {
            assert!(
                message.contains("resource missing"),
                "keeps the message: {message}"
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
    let described = viewer_budget_error("the lighting update", error);
    let text = described.to_string();
    assert!(
        text.starts_with("the lighting update:"),
        "names what was refused first: {text}"
    );
}

#[test]
fn a_small_budget_refusal_still_names_both_values() {
    let error = ViewerError::Configuration(ConfigurationError::Budget {
        required: 1025,
        budget: 1024,
    });
    let described = viewer_budget_error("the UI overlay", error);
    let text = described.to_string();
    assert!(
        text.contains("1025") && text.contains("1024"),
        "names both: {text}"
    );
}
