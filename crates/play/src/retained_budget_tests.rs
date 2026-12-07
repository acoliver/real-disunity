//! The presentation budget play holds a scene to follows the scene's own allocation peak up to a
//! cap. The viewer resolves the policy against the live inventory at startup and at every
//! replacement; these tests resolve play's policy the same way, through `render-gpu`'s admission.

use std::collections::BTreeSet;
use std::convert::Infallible;

use worldrunner_render_gpu::configuration::{AllocationBudgetPolicy, ConfigurationError};
use worldrunner_scene_viewer::{PresentationBudget, PresentationBudgetPolicy};

use super::{PRESENTATION_BUDGET, PlayerWindow, viewer_options};

/// What Old World's `RomeTurn42` needs with its units and animals drawn (gpujob 000835), over the
/// viewer's fixed 1 GiB default.
const ROME_WITH_UNITS: u64 = 1_115_354_872;

fn allocation_policy() -> AllocationBudgetPolicy {
    let PresentationBudgetPolicy::Derived {
        headroom_bytes,
        granularity_bytes,
        cap_bytes,
    } = PRESENTATION_BUDGET
    else {
        panic!("play's presentation budget follows the scene: {PRESENTATION_BUDGET:?}");
    };
    AllocationBudgetPolicy::Derived {
        headroom_bytes,
        granularity_bytes,
        cap_bytes,
    }
}

fn cap() -> u64 {
    let PresentationBudgetPolicy::Derived {
        cap_bytes: Some(cap),
        ..
    } = PRESENTATION_BUDGET
    else {
        panic!("play's presentation budget has a cap: {PRESENTATION_BUDGET:?}");
    };
    cap
}

#[test]
fn the_viewer_starts_with_plays_presentation_budget() {
    let options = viewer_options(&PlayerWindow {
        title: String::new(),
        size: [1, 1],
        fixed_dt: None,
        max_frames: None,
        capture_frames: BTreeSet::new(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    });
    assert_eq!(options.presentation_budget, PRESENTATION_BUDGET);
}

#[test]
fn a_scene_over_the_fixed_default_is_admitted_under_the_cap() {
    let fixed = AllocationBudgetPolicy::Fixed(
        worldrunner_render_gpu::configuration::AllocationBudget(PresentationBudget::default().0),
    );
    assert!(
        matches!(
            fixed.resolve::<Infallible>(ROME_WITH_UNITS),
            Err(ConfigurationError::Budget { .. })
        ),
        "the scene is over the viewer's fixed default"
    );
    let budget = allocation_policy()
        .resolve::<Infallible>(ROME_WITH_UNITS)
        .unwrap();
    assert!(budget.0 >= ROME_WITH_UNITS, "{budget:?}");
    assert!(budget.0 <= cap(), "{budget:?}");
}

#[test]
fn a_scene_over_the_cap_is_refused() {
    let required = cap() + 1;
    assert!(matches!(
        allocation_policy().resolve::<Infallible>(required),
        Err(ConfigurationError::Budget { required: r, budget }) if r == required && budget == cap()
    ));
}
