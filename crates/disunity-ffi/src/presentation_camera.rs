//! A screen-only refresh for a caller that already shows the game screen.
//!
//! The retained driver keeps the game's own screen and needs only the UI, the
//! lights, the shadow switch and the presented camera. This refresh extracts
//! those four from the live world and stores them where the usual reads look,
//! without extracting quads, coverage, mesh objects or a world picture.

use crate::{
    DisunityResult,
    callbacks::mutate,
    presentation::DisunityPresentation,
    presentation_profile::{self as profiling, PrepareProfile, timed_ns},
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
        let profiled = crate::graphics_snapshot::profile_active();
        let mut profile = profiled.then(|| PrepareProfile::counting(&[]));
        let mut timings = profiled.then(FrameTimings::default);
        let ui = extract_ui_frame_timed(&mut s.native, &s.fonts, [width, height], timings.as_mut())
            .map_err(crate::errors::AbiError::from)?;
        if let (Some(profile), Some(timings)) = (profile.as_mut(), timings) {
            profile.add_extraction(timings, &s.objects);
        }
        let mut plan = s.world_plan.clone().ok_or("no prepared frame to reuse")?;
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
        timed_ns(compose, || {
            crate::presentation::compose_ui(&mut plan, &ui, glyph_floor)
        })?;
        let lights = extract_lights(&s.native).map_err(crate::errors::AbiError::from)?;
        let render_shadows =
            presented_render_shadows(&s.native).map_err(crate::errors::AbiError::from)?;
        let header = camera_header(&s.native, width, height)?;
        s.presentation = Some(plan);
        s.ui_presentation = Some(ui.presentation.clone());
        s.lights = lights;
        s.render_shadows = render_shadows;
        s.prepare_profile = profile.map(|profile| profile.decided(profiling::SCREEN));
        // SAFETY: `output` is writable for one presentation header, as checked above.
        unsafe { *output = header };
        Ok(())
    })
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
