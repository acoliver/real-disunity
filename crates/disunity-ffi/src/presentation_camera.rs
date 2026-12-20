//! A screen-only refresh for a caller that already shows the game screen.
//!
//! The retained driver keeps the game's own screen and needs only the UI, the
//! lights, the shadow switch and the presented camera. This refresh extracts
//! those four from the live world and stores them where the usual reads look,
//! without extracting quads, coverage, mesh objects or a world picture.

use crate::{DisunityResult, callbacks::mutate, presentation::DisunityPresentation};
use worldrunner_world_simulation::presentation::{
    camera_data::presented_render_shadows, frame::extract_ui_frame_timed,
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
        let ui = extract_ui_frame_timed(&mut s.native, &s.fonts, [width, height], None)
            .map_err(crate::errors::AbiError::from)?;
        let mut plan = s.world_plan.clone().ok_or("no prepared frame to reuse")?;
        crate::presentation::compose_ui(&mut plan, &ui, glyph_floor)?;
        let lights = extract_lights(&s.native).map_err(crate::errors::AbiError::from)?;
        let render_shadows =
            presented_render_shadows(&s.native).map_err(crate::errors::AbiError::from)?;
        let header = camera_header(&s.native, width, height)?;
        s.presentation = Some(plan);
        s.ui_presentation = Some(ui.presentation.clone());
        s.lights = lights;
        s.render_shadows = render_shadows;
        unsafe { *output = header };
        Ok(())
    })
}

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
