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
        cause: Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device lost".into(),
            ),
        ),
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

/// What Old World's `RomeTurn42` needs with its units and animals drawn (gpujob 000835).
const ROME_WITH_UNITS: u64 = 1_115_354_872;

fn play_cap() -> u64 {
    super::viewer_options(&super::retained_screen_tests::window(&[]))
        .presentation_cap_bytes
        .expect("play sets a presentation cap")
}

fn admit(required: u64) -> Result<(), ConfigurationError<std::convert::Infallible>> {
    use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationBudgetPolicy};
    AllocationBudgetPolicy::Fixed(AllocationBudget(play_cap()))
        .resolve(required)
        .map(drop)
}

#[test]
fn play_caps_the_viewer_at_two_gibibytes() {
    assert_eq!(play_cap(), 2_147_483_648);
}

#[test]
fn a_scene_over_the_fixed_default_is_admitted_under_the_cap() {
    const { assert!(ROME_WITH_UNITS > worldrunner_scene_viewer::DEFAULT_PRESENTATION_CAP_BYTES) };
    admit(ROME_WITH_UNITS).unwrap();
}

#[test]
fn a_scene_over_the_cap_is_refused() {
    let over = play_cap() + 1;
    assert!(matches!(
        admit(over),
        Err(ConfigurationError::Budget { required, budget }) if required == over && budget == over - 1
    ));
}

#[test]
fn play_storage_over_two_gibibytes_does_not_reduce_its_presentation_cap() {
    use crate::gpu_device::headless;
    use worldrunner_render_gpu::census::ResourceClass;
    use worldrunner_scene_viewer::{RetainedDriver, RetainedHost, RetainedTick};

    struct Driver;
    impl RetainedDriver for Driver {
        fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
            Ok(())
        }
    }

    let (mut gpu, options) = headless::shared([64, 64]);
    assert_eq!(options.presentation_cap_bytes, Some(2 << 30));
    let authority = headless::authority(&mut gpu, &options);
    let census = authority.census();
    census.set_device_local(0);
    assert_eq!(census.capacity(), None);
    let _play = census.track_owned(ResourceClass::Texture, "Play runtime", 2_414_712_096);
    let scene = crate::scene_tables::SceneTables::initial_scene(None).unwrap();
    let host = RetainedHost::new(scene, options).unwrap();
    let mut driver = Driver;
    let mut run = host.windowless(&mut driver, Some(gpu)).unwrap();
    assert!(census.snapshot().total() > 2_414_712_096);
    assert_eq!(census.capacity(), None);
    run.shutdown().unwrap();
}
