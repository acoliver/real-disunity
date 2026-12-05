//! Shadow receivers: the terrain sources that sample the directional shadow map at set two,
//! in the contexts that carry one, with the shadow group of two frame slots.

use wgpu::BindGroup;

use super::{Case, Rig, Source, Target, capture, drawable, scenes};
use crate::device::GpuContext;
use crate::dynamic::capture_tests::shadow_receivers::{SETS, pipelines};
use crate::dynamic::capture_tests::{context, shadow_fixture};
use crate::renderer::depth::DepthMode;

/// The shadow map the receivers sample: four layers cleared to one depth, so the terrain's
/// height decides which fragments are shadowed.
pub(super) struct Shadow {
    pub groups: [BindGroup; 2],
}

impl Shadow {
    pub(super) fn new(context: &GpuContext) -> Self {
        Self {
            groups: shadow_fixture::groups(context),
        }
    }
}

fn shadowed(source: Source, mode: DepthMode) -> usize {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    if !drawable(&context, source) {
        return 0;
    }
    let shadow = Shadow::new(&context);
    let mut run = 0;
    for set in SETS
        .iter()
        .filter(|set| mode == DepthMode::Independent || set.samples == 1)
    {
        if !set.supported(&context) {
            println!(
                "TERRAIN-CAPTURE config={} depth={mode:?} source={} skipped: format or samples unsupported",
                set.name,
                source.name()
            );
            continue;
        }
        let (built, screen) = pipelines(&context, set);
        let formats = set.formats();
        let rig = Rig::new(
            &context,
            &built,
            &source.scene(),
            (source, scenes::frame(scenes::pose())),
        );
        let built = built.for_depth(mode);
        for (slot, group) in shadow.groups.iter().enumerate() {
            let name = format!("{}-slot{slot}", set.name);
            capture(
                &rig,
                &Case {
                    name: &name,
                    source: source.name(),
                    target: Target {
                        formats: &formats,
                        samples: set.samples,
                    },
                    pipelines: &built,
                    screen: screen.as_ref(),
                    shadow: Some(group),
                },
            );
            run += 1;
        }
    }
    println!(
        "TERRAIN-CAPTURE-SUMMARY set=shadow depth={mode:?} source={} compared={run}",
        source.name()
    );
    run
}

#[test]
fn shadow_receiving_plain_terrain_draws() {
    assert!(shadowed(Source::Plain, DepthMode::Independent) > 0);
}

#[test]
fn shadow_receiving_page_terrain_draws() {
    assert!(shadowed(Source::Pages, DepthMode::Independent) > 0);
}

#[test]
fn shadow_receiving_layered_terrain_draws() {
    shadowed(Source::Layered, DepthMode::Independent);
}

#[test]
fn shadow_receiving_layered_page_terrain_draws() {
    shadowed(Source::LayeredPages, DepthMode::Independent);
}

#[test]
fn shadow_receiving_plain_terrain_draws_with_depth_reuse() {
    assert!(shadowed(Source::Plain, DepthMode::Reuse) > 0);
}

#[test]
fn shadow_receiving_page_terrain_draws_with_depth_reuse() {
    assert!(shadowed(Source::Pages, DepthMode::Reuse) > 0);
}

#[test]
fn shadow_receiving_layered_terrain_draws_with_depth_reuse() {
    shadowed(Source::Layered, DepthMode::Reuse);
}

#[test]
fn shadow_receiving_layered_page_terrain_draws_with_depth_reuse() {
    shadowed(Source::LayeredPages, DepthMode::Reuse);
}
