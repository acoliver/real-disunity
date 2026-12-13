//! The native image's account of its last prepare-from-base, for an update that is profiled.
use std::fmt;

use super::PrepareProfileCall;
use crate::{DisunityHost, HostError, gpu_flush::symbol, native};

const DECISIONS: [&str; 4] = ["full", "same", "changed", "ui"];

/// How the last prepare against a base went: the decision, the world feed rows since the base by
/// kind, and the seconds each part of the extraction took. It prints as the `key=value` fields
/// Play adds to an update's work counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrepareProfile(native::DisunityPrepareProfile);

impl PrepareProfile {
    /// The profile the record holds, or none when the prepare was not profiled.
    pub(super) fn decode(
        record: native::DisunityPrepareProfile,
    ) -> Result<Option<Self>, HostError> {
        if record.valid == 0 {
            return Ok(None);
        }
        if record.decision as usize >= DECISIONS.len() {
            return Err(HostError::Managed(format!(
                "native prepare profile has unknown decision {}",
                record.decision
            )));
        }
        Ok(Some(Self(record)))
    }
}

impl fmt::Display for PrepareProfile {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let record = &self.0;
        let seconds = |ns: u64| ns as f64 / 1e9;
        write!(
            out,
            "prepare_decision={} feed_object={} feed_transform={} feed_renderer={} \
             feed_light={} feed_camera={} feed_ui={} extract_world={:.6} \
             extract_ui_orders={:.6} extract_ui_sync={:.6} extract_ui_refresh={:.6} \
             extract_ui_assemble={:.6} extract_meshes={:.6} extract_lights={:.6} \
             compose_ui={:.6}",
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
        )
    }
}

impl DisunityHost {
    /// The profile of the last prepare against a base, when the update is profiled (see
    /// [`DisunityHost::profile_graphics_update`]); none otherwise.
    pub fn presentation_prepare_profile(&self) -> Result<Option<PrepareProfile>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let read: PrepareProfileCall =
            symbol(&self._library, b"disunity_presentation_prepare_profile\0")?;
        let mut record = native::DisunityPrepareProfile::default();
        self.check(unsafe { read(world, &mut record) })?;
        PrepareProfile::decode(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let profile = PrepareProfile::decode(record()).unwrap().unwrap();
        assert_eq!(
            profile.to_string(),
            "prepare_decision=ui feed_object=0 feed_transform=4 feed_renderer=0 feed_light=0 \
             feed_camera=0 feed_ui=2 extract_world=0.000000 extract_ui_orders=0.001500 \
             extract_ui_sync=0.000100 extract_ui_refresh=0.001000 extract_ui_assemble=0.000300 \
             extract_meshes=0.000000 extract_lights=0.000000 compose_ui=0.000250"
        );
    }

    #[test]
    fn every_decision_has_its_name() {
        for (code, name) in [(0, "full"), (1, "same"), (2, "changed"), (3, "ui")] {
            let profile = PrepareProfile::decode(native::DisunityPrepareProfile {
                decision: code,
                ..record()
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
        let none = PrepareProfile::decode(native::DisunityPrepareProfile::default());
        assert_eq!(none.unwrap(), None);
    }

    #[test]
    fn an_unknown_decision_is_an_error_naming_it() {
        let failed = PrepareProfile::decode(native::DisunityPrepareProfile {
            decision: 9,
            ..record()
        })
        .unwrap_err();
        assert!(
            matches!(&failed, HostError::Managed(m) if m.contains('9')),
            "{failed:?}"
        );
    }
}
