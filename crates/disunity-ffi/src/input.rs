//! Timestamped input ingress and phase-specific native projections.
use crate::{DisunityResult, callbacks::observe};
use worldrunner_world_simulation::{
    AxisId, InputAction, InputEvent, InputPhase, KeyCode, PointerButton, PointerEvent,
    PointerWheel, TimeSpan,
};

#[unsafe(no_mangle)]
pub extern "C" fn disunity_input_push(
    world: u64,
    num: u64,
    den: u64,
    kind: u32,
    code: u32,
    value: f32,
) -> DisunityResult {
    observe(world, |session| {
        let timestamp = TimeSpan::new(num, den).map_err(crate::errors::AbiError::from)?;
        let action = match kind {
            0 if value == 0.0 || value == 1.0 => InputAction::Key(
                KeyCode(u16::try_from(code).map_err(|_| "invalid input event")?),
                value == 1.0,
            ),
            1 => InputAction::Axis(
                AxisId(u16::try_from(code).map_err(|_| "invalid input event")?),
                value,
            ),
            2 if value == 0.0 || value == 1.0 => InputAction::Focus(value == 1.0),
            _ => return Err("invalid input event".into()),
        };
        session
            .native
            .push_input(&[InputEvent { timestamp, action }])
            .map_err(crate::errors::AbiError::from)
    })
}

/// Queues a pointer observation in the world's ordinary input stream.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_input_pointer_push(
    world: u64,
    num: u64,
    den: u64,
    kind: u32,
    code: u32,
    x: f64,
    y: f64,
) -> DisunityResult {
    observe(world, |session| {
        let timestamp = TimeSpan::new(num, den).map_err(crate::errors::AbiError::from)?;
        if !x.is_finite() || !y.is_finite() {
            return Err("pointer coordinates and wheel values must be finite".into());
        }
        let event = match kind {
            0 => PointerEvent::Moved([x, y]),
            1 if code <= 2 && (x == 0.0 || x == 1.0) => PointerEvent::Button {
                button: pointer_button(code),
                pressed: x == 1.0,
            },
            2 => PointerEvent::Wheel(PointerWheel::Lines([x, y])),
            3 => PointerEvent::Wheel(PointerWheel::Pixels([x, y])),
            4 if code == 0 && x == 0.0 && y == 0.0 => PointerEvent::Cancel,
            _ => return Err("invalid pointer event".into()),
        };
        session
            .native
            .push_input(&[InputEvent {
                timestamp,
                action: InputAction::Pointer(event),
            }])
            .map_err(crate::errors::AbiError::from)
    })
}

fn pointer_button(code: u32) -> PointerButton {
    match code {
        0 => PointerButton::Left,
        1 => PointerButton::Right,
        2 => PointerButton::Middle,
        _ => unreachable!("button code is validated"),
    }
}

/// Reads the pointer projection for the callback phase.
///
/// # Safety
/// `position` and `wheel` each point to two writable f64 values; `state` points to a writable u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_pointer_read(
    world: u64,
    phase: u32,
    button: u32,
    position: *mut f64,
    state: *mut u32,
    wheel: *mut f64,
) -> DisunityResult {
    if phase > 1 || button > 2 || position.is_null() || state.is_null() || wheel.is_null() {
        return DisunityResult::invalid_argument();
    }
    observe(world, |session| {
        let phase = if phase == 1 {
            InputPhase::Fixed
        } else {
            InputPhase::Dynamic
        };
        let pointer = &session.native.input(phase).pointer;
        let button = pointer_button(button);
        let [x, y] = pointer.position.unwrap_or([0.0, 0.0]);
        let bits = u32::from(pointer.held.contains(&button))
            | (u32::from(pointer.down.contains(&button)) << 1)
            | (u32::from(pointer.up.contains(&button)) << 2)
            | (u32::from(pointer.position.is_some()) << 3);
        let scroll = legacy_scroll_units(pointer.wheel_lines, pointer.wheel_pixels);
        // SAFETY: The caller guarantees `position` and `wheel` are writable for two f64 values and `state` for one
        // u32, and the check above rejects null.
        unsafe {
            *position = x;
            *position.add(1) = y;
            *state = bits;
            *wheel = scroll[0];
            *wheel.add(1) = scroll[1];
        }
        Ok(())
    })
}

/// # Safety
/// `keys` and `axis` are writable for one value each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_input_read(
    world: u64,
    phase: u32,
    code: u32,
    keys: *mut u32,
    axis: *mut f32,
) -> DisunityResult {
    if keys.is_null() || axis.is_null() || phase > 1 {
        return DisunityResult::invalid_argument();
    }
    let Ok(code) = u16::try_from(code) else {
        return DisunityResult::invalid_argument();
    };
    observe(world, |session| {
        let view = session.native.input(if phase == 1 {
            InputPhase::Fixed
        } else {
            InputPhase::Dynamic
        });
        let key = KeyCode(code);
        // SAFETY: `keys` and `axis` are non-null and writable for one value each by the caller contract and preceding checks.
        unsafe {
            *keys = u32::from(view.held.contains(&key))
                | (u32::from(view.down.contains(&key)) << 1)
                | (u32::from(view.up.contains(&key)) << 2);
            *axis = view.axes.get(&AxisId(code)).copied().unwrap_or(0.0);
        }
        Ok(())
    })
}

fn legacy_scroll_units(lines: [f64; 2], pixels: [f64; 2]) -> [f64; 2] {
    [lines[0] + pixels[0] / 120.0, lines[1] + pixels[1] / 120.0]
}

#[cfg(test)]
mod pointer_tests {
    use super::legacy_scroll_units;

    #[test]
    fn pixel_wheel_uses_one_hundred_twenty_pixels_per_legacy_line() {
        assert_eq!(
            legacy_scroll_units([1.5, -2.0], [60.0, -240.0]),
            [2.0, -4.0]
        );
    }
}
