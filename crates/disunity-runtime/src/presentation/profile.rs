//! The native image's account of its last prepare-from-base, for an update that is profiled.
use std::fmt;

use crate::ffi::presentation_profile::{PrepareProfile as NativeProfile, read_prepare_profile};
use crate::{DisunityHost, HostError};

const DECISIONS: [&str; 5] = ["full", "same", "changed", "ui", "screen"];

/// How the last prepare against a base went: the decision, the world feed rows since the base by
/// kind, and the seconds each part of the extraction took. It prints as the `key=value` fields
/// Play adds to an update's work counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrepareProfile(NativeProfile);

impl PrepareProfile {
    /// The profile the record holds, or none when the prepare was not profiled.
    pub(super) fn decode(profile: NativeProfile) -> Result<Option<Self>, HostError> {
        let record = &profile.record;
        if record.valid == 0 {
            return Ok(None);
        }
        if record.decision as usize >= DECISIONS.len() {
            return Err(HostError::Managed(format!(
                "native prepare profile has unknown decision {}",
                record.decision
            )));
        }
        Ok(Some(Self(profile)))
    }
}

impl fmt::Display for PrepareProfile {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let record = &self.0.record;
        let counts = self.0.ui_counts;
        let seconds = |ns: u64| ns as f64 / 1e9;
        write!(
            out,
            "prepare_decision={} feed_object={} feed_transform={} feed_renderer={} \
             feed_light={} feed_camera={} feed_ui={} extract_world={:.6} \
             extract_ui_orders={:.6} extract_ui_sync={:.6} extract_ui_refresh={:.6} \
             extract_ui_assemble={:.6} extract_meshes={:.6} extract_lights={:.6} \
             compose_ui={:.6} ui_leaf_patches={} ui_whole_refreshes={} ui_fallbacks={} \
             ui_canvases={} ui_draws={} ui_changed={}",
            DECISIONS[record.decision as usize],
            record.feed_objects,
            record.feed_transforms,
            record.feed_renderers,
            record.feed_lights,
            record.feed_cameras,
            record.feed_ui,
            seconds(record.world_ns),
            seconds(record.ui_orders_ns),
            seconds(record.ui_sync_ns),
            seconds(record.ui_refresh_ns),
            seconds(record.ui_assemble_ns),
            seconds(record.meshes_ns),
            seconds(record.lights_ns),
            seconds(record.compose_ns),
            counts.leaf_patches,
            counts.whole_refreshes,
            counts.fallbacks,
            self.0.ui_canvases,
            self.0.ui_draws,
            format_ui_changed(&self.0.ui_changed),
        )
    }
}

fn format_ui_changed(rows: &[crate::ffi::presentation_profile::UiCanvasRefresh]) -> String {
    if rows.is_empty() {
        return "none".into();
    }
    rows.iter()
        .map(|row| {
            format!(
                "{}/{}/{}/{}/{}/{}",
                row.handle, row.kind, row.flags, row.changed_objects, row.draws, row.nodes
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

impl DisunityHost {
    /// The profile of the last prepare against a base, when the update is profiled (see
    /// [`DisunityHost::profile_graphics_update`]); none otherwise.
    pub fn presentation_prepare_profile(&self) -> Result<Option<PrepareProfile>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let mut profile = NativeProfile::default();
        self.check(read_prepare_profile(world, &mut profile))?;
        PrepareProfile::decode(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native;
    use worldrunner_world_simulation::presentation::frame::UiRefreshCounts;

    fn record() -> native::DisunityPrepareProfile {
        native::DisunityPrepareProfile {
            valid: 1,
            decision: 3,
            feed_transforms: 4,
            feed_ui: 2,
            ui_orders_ns: 1_500_000,
            compose_ns: 250_000,
            ui_sync_ns: 100_000,
            ui_refresh_ns: 1_000_000,
            ui_assemble_ns: 300_000,
            ..Default::default()
        }
    }

    #[test]
    fn a_profile_prints_the_decision_feed_rows_and_extraction_seconds_as_fields() {
        let profile = PrepareProfile::decode(NativeProfile {
            record: record(),
            ui_counts: UiRefreshCounts {
                leaf_patches: 7,
                whole_refreshes: 3,
                fallbacks: 1,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            profile.to_string(),
            "prepare_decision=ui feed_object=0 feed_transform=4 feed_renderer=0 feed_light=0 \
             feed_camera=0 feed_ui=2 extract_world=0.000000 extract_ui_orders=0.001500 \
             extract_ui_sync=0.000100 extract_ui_refresh=0.001000 extract_ui_assemble=0.000300 \
             extract_meshes=0.000000 extract_lights=0.000000 compose_ui=0.000250 \
             ui_leaf_patches=7 ui_whole_refreshes=3 ui_fallbacks=1 ui_canvases=0 ui_draws=0 \
             ui_changed=none"
        );
    }

    #[test]
    fn every_decision_has_its_name() {
        for (code, name) in [(0, "full"), (1, "same"), (2, "changed"), (3, "ui")] {
            let profile = PrepareProfile::decode(NativeProfile {
                record: native::DisunityPrepareProfile {
                    decision: code,
                    ..record()
                },
                ..Default::default()
            })
            .unwrap()
            .unwrap();
            assert!(
                profile
                    .to_string()
                    .starts_with(&format!("prepare_decision={name} ")),
                "{profile}"
            );
        }
    }

    #[test]
    fn an_unprofiled_prepare_has_no_profile() {
        let none = PrepareProfile::decode(NativeProfile::default());
        assert_eq!(none.unwrap(), None);
    }

    #[test]
    fn a_screen_refresh_decision_prints_screen() {
        let decoded = PrepareProfile::decode(NativeProfile {
            record: native::DisunityPrepareProfile {
                decision: 4,
                ..record()
            },
            ..Default::default()
        });
        assert!(
            decoded
                .unwrap()
                .unwrap()
                .to_string()
                .starts_with("prepare_decision=screen ")
        );
    }

    #[test]
    fn canvas_rows_print_the_raw_handle_and_refresh_details() {
        let profile = PrepareProfile::decode(NativeProfile {
            record: record(),
            ui_canvases: 1,
            ui_draws: 2,
            ui_changed: vec![crate::ffi::presentation_profile::UiCanvasRefresh {
                handle: 17,
                kind: "whole",
                flags: 1,
                changed_objects: 0,
                draws: 2,
                nodes: 3,
            }],
            ..Default::default()
        })
        .unwrap()
        .unwrap();
        assert!(profile.to_string().contains("ui_changed=17/whole/1/0/2/3"));
    }

    #[test]
    fn decision_five_is_still_refused() {
        assert!(
            PrepareProfile::decode(NativeProfile {
                record: native::DisunityPrepareProfile {
                    decision: 5,
                    ..record()
                },
                ..Default::default()
            })
            .unwrap_err()
            .to_string()
            .contains('5')
        );
    }

    #[test]
    fn an_unknown_decision_is_an_error_naming_it() {
        let failed = PrepareProfile::decode(NativeProfile {
            record: native::DisunityPrepareProfile {
                decision: 9,
                ..record()
            },
            ..Default::default()
        })
        .unwrap_err();
        assert!(
            matches!(&failed, HostError::Managed(m) if m.contains('9')),
            "{failed:?}"
        );
    }
}
