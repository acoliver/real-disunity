//! A screen-only refresh for a caller that already shows the game screen.
//!
//! The retained driver keeps the game's own screen and needs only the UI, the
//! lights, the shadow switch and the presented camera. This refresh extracts
//! those four from the live world and stores them where the usual reads look,
//! without extracting quads, coverage, mesh objects or a world picture.

use crate::{
    DisunityResult,
    callbacks::mutate,
    graphics_snapshot::{measure_phase, profile_active},
    presentation::DisunityPresentation,
    presentation_profile::{self as profiling, PrepareProfile, timed_ns},
    profile::record_profile,
};
use worldrunner_world_simulation::presentation::{
    camera_data::presented_render_shadows,
    frame::{FrameTimings, extract_ui_frame_timed},
    light_views::extract_lights,
};

/// Refreshes the UI, lights, shadow switch and presented camera for `width` by
/// `height`, and writes the camera header into `output`. Fails when no full
/// extraction has stored a world picture to compose the UI over.
///
/// # Safety
/// `output` is writable for one presentation header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_screen(
    world: u64,
    width: u32,
    height: u32,
    glyph_floor: u64,
    output: *mut DisunityPresentation,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        s.prepare_profile = None;
        let profiled = profile_active();
        let mut profile = profiled.then(|| PrepareProfile::counting(&[]));
        let mut timings = profiled.then(FrameTimings::default);
        let ui = measure_phase("screen_extract_ui", || {
            extract_ui_frame_timed(&mut s.native, &s.fonts, [width, height], timings.as_mut())
        })
        .map_err(crate::errors::AbiError::from)?;
        if let (Some(profile), Some(timings)) = (profile.as_mut(), timings) {
            record_ui(world, &timings);
            profile.add_extraction(timings, &s.objects);
        }
        let mut plan = measure_phase("screen_clone_plan", || s.world_plan.clone())
            .ok_or("no prepared frame to reuse")?;
        // The stored plan was extracted at the size of its last full
        // extraction; a resize since then leaves its camera at the old
        // viewport while the UI above was prepared at the new one, and the
        // compose refuses the mismatch. Retarget the stored camera to the
        // refresh size so the compose sees one viewport.
        worldrunner_world_simulation::presentation::extraction::retarget_plan_camera(
            &mut plan,
            [width, height],
        )
        .map_err(crate::errors::AbiError::from)?;
        let compose = profile
            .as_mut()
            .map(|profile| &mut profile.record.compose_ns);
        measure_phase("screen_compose_ui", || {
            timed_ns(compose, || {
                crate::presentation::compose_ui(&mut plan, &ui, glyph_floor)
            })
        })?;
        let lights = extract_lights(&s.native).map_err(crate::errors::AbiError::from)?;
        let render_shadows =
            presented_render_shadows(&s.native).map_err(crate::errors::AbiError::from)?;
        let header = camera_header(&s.native, width, height)?;
        measure_phase("screen_store", || {
            s.presentation = Some(plan);
            s.ui_presentation = Some(ui.presentation.clone());
        });
        s.lights = lights;
        s.render_shadows = render_shadows;
        s.prepare_profile = profile.map(|profile| profile.decided(profiling::SCREEN));
        // SAFETY: `output` is writable for one presentation header, as checked above.
        unsafe { *output = header };
        Ok(())
    })
}

/// Records where the UI extraction spent its time and how much of the UI it rebuilt.
fn record_ui(world: u64, timings: &FrameTimings) {
    for (stage, time) in [
        ("screen_ui_sync", timings.ui_sync),
        ("screen_ui_refresh", timings.ui_refresh),
        ("screen_ui_layout", timings.ui_layout),
        (
            "screen_ui_remove_dependencies",
            timings.ui_remove_dependencies,
        ),
        ("screen_ui_add_dependencies", timings.ui_add_dependencies),
        (
            "screen_ui_layout_dependencies",
            timings.ui_layout_dependencies,
        ),
        ("screen_ui_owned_components", timings.ui_owned_components),
        ("screen_ui_ancestry", timings.ui_ancestry),
        ("screen_ui_refresh_clips", timings.ui_refresh_clips),
        ("screen_ui_uses_mask", timings.ui_uses_mask),
        (
            "screen_ui_drop_previous_layout",
            timings.ui_drop_previous_layout,
        ),
        ("screen_ui_layout_inputs", timings.ui_layout_inputs),
        ("screen_ui_layout_resolve", timings.ui_layout_resolve),
        ("screen_ui_layout_rectangles", timings.ui_layout_rectangles),
        ("screen_ui_layout_sort", timings.ui_layout_sort),
        ("screen_ui_counting", timings.ui_counting),
        ("screen_ui_rows", timings.ui_rows),
        ("screen_ui_assemble", timings.ui_assemble),
    ] {
        record_profile(world, "phase", stage, time.as_nanos());
    }
    let counts = timings.ui_counts;
    for (name, count) in [
        ("screen_ui_whole_refreshes", counts.whole_refreshes),
        ("screen_ui_leaf_patches", counts.leaf_patches),
        ("screen_ui_fallbacks", counts.fallbacks),
        ("screen_ui_nodes", counts.nodes),
        ("screen_ui_rectangles", counts.rectangles),
        ("screen_ui_hidden_rectangles", counts.hidden_rectangles),
        ("screen_ui_changed_rectangles", counts.changed_rectangles),
        ("screen_ui_cause_hierarchy", counts.causes.hierarchy),
        ("screen_ui_cause_activity", counts.causes.activity),
        ("screen_ui_cause_enabled", counts.causes.enabled),
        ("screen_ui_cause_rect", counts.causes.rect),
        ("screen_ui_cause_transform", counts.causes.transform),
        ("screen_ui_cause_render", counts.causes.render),
        ("screen_ui_cause_frame_inputs", counts.causes.frame_inputs),
        ("screen_ui_cause_discovery", counts.causes.discovery),
    ] {
        record_profile(world, "count", name, u128::from(count));
    }
}

#[cfg(test)]
#[path = "presentation_camera_tests.rs"]
mod tests;

fn camera_header(
    native: &worldrunner_world_simulation::World,
    width: u32,
    height: u32,
) -> Result<DisunityPresentation, crate::errors::AbiError> {
    use worldrunner_world_simulation::presentation::extraction::presented_camera;
    let mut header = DisunityPresentation {
        width,
        height,
        ..Default::default()
    };
    if let Some((_, state)) =
        presented_camera(native, [width, height]).map_err(crate::errors::AbiError::from)?
    {
        header.present = 1;
        crate::presentation::write_header_camera(&mut header, &state);
    }
    Ok(header)
}
