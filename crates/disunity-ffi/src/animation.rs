//! Animation assets and animator playback over the world's animation store.
//!
//! A clip is registered with its transform curves, a controller with its states, and an
//! animator's controller, speed and pause state and state queries are forwarded to the world.
//! Handles are the world's dense clip and controller ids plus the component handle of an
//! animator; a clip or controller handle is the u64 of its id. The functions here only move
//! data; every validation lives in `world_simulation`'s `animation` module.

use crate::{
    DisunityResult,
    callbacks::{mutate, read},
    errors::AbiError,
    physics::component,
};
use worldrunner_world_simulation::{
    ComponentHandle,
    animation::{
        AnimationClip, AnimatorController, ControllerState, Curve, CurveTarget, Key,
        TransformCurve, WeightedMode, WrapMode,
    },
};

/// One key of a curve, as the managed side authors it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityKey {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub in_weight: f32,
    pub out_weight: f32,
    pub weighted_mode: u32,
}

/// One component curve of a transform curve, read through the `curves` argument of
/// `disunity_animation_clip_register`: `channel` names the component inside the target
/// kind, `count` is the number of keys, and `keys` reads that many key records.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityCurve {
    pub channel: u32,
    pub count: u32,
    /// The address of `count` key records.
    pub keys: u64,
}

/// One transform curve of a clip: `path` is the null-terminated path below the animator's
/// object (a u64 address), `target` is 0 for translation, 1 for rotation or 2 for scale,
/// and `curves` is the address of `curve_count` component curves.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityTransformCurve {
    pub path: u64,
    pub target: u32,
    pub curve_count: u32,
    pub curves: u64,
}

/// One curve a clip holds that the world cannot play, described by a null-terminated
/// UTF-8 string naming its path, component type and property.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityUnsupportedCurve {
    pub text: u64,
}

/// One state of a controller: its short and full-path name hashes, the registered clip it
/// plays (0 for none) and its own speed.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityControllerState {
    pub short_name_hash: i32,
    pub full_path_hash: i32,
    pub clip: u64,
    pub speed: f32,
}

/// An animator's current state, as the world reports it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityAnimatorState {
    pub present: u32,
    pub short_name_hash: i32,
    pub full_path_hash: i32,
    pub clip: u64,
    pub time: f64,
    pub normalized_time: f64,
    pub length: f32,
    pub looping: u32,
    pub speed: f32,
}

fn key(value: DisunityKey) -> Result<Key, AbiError> {
    let weighted_mode = match value.weighted_mode {
        0 => WeightedMode::None,
        1 => WeightedMode::In,
        2 => WeightedMode::Out,
        3 => WeightedMode::Both,
        _ => return Err("a key's weighted mode is not one of None, In, Out or Both".into()),
    };
    Ok(Key {
        time: value.time,
        value: value.value,
        in_slope: value.in_slope,
        out_slope: value.out_slope,
        in_weight: value.in_weight,
        out_weight: value.out_weight,
        weighted_mode,
    })
}

fn curve(value: DisunityCurve) -> Result<Curve, AbiError> {
    if value.count > 0 && value.keys == 0 {
        return Err("a curve with keys has no key pointer".into());
    }
    if value.count == 0 {
        return Err("a curve has no keys".into());
    }
    // SAFETY: The caller contract guarantees `keys` is aligned, live, and readable for `count` records; the zero-address check above rejects null and count bounds the slice.
    let keys = unsafe {
        std::slice::from_raw_parts(value.keys as *const DisunityKey, value.count as usize)
    };
    keys.iter()
        .map(|&raw| key(raw))
        .collect::<Result<Vec<_>, _>>()
        .map(|keys| Curve { keys })
}

fn read_text(value: u64, null_message: &str, utf8_message: &str) -> Result<String, AbiError> {
    if value == 0 {
        return Err(null_message.into());
    }
    let value = value as *const u8;
    let mut bytes = Vec::new();
    let mut offset = 0usize;
    loop {
        // SAFETY: The caller contract guarantees `value` points to a live null-terminated string; the nonzero check above rejects null, and the terminator ends these reads.
        let byte = unsafe { *value.add(offset) };
        if byte == 0 {
            break;
        }
        bytes.push(byte);
        offset += 1;
    }
    String::from_utf8(bytes).map_err(|_| AbiError::from(utf8_message))
}

fn path(value: u64) -> Result<String, AbiError> {
    read_text(
        value,
        "a curve's path is null",
        "a curve's path is not UTF-8",
    )
}

fn unsupported_description(value: u64) -> Result<String, AbiError> {
    read_text(
        value,
        "an unsupported curve's description is null",
        "an unsupported curve's description is not UTF-8",
    )
}

fn channels<const N: usize>(curves: &[DisunityCurve]) -> Result<[Option<Curve>; N], AbiError> {
    // Check the complete channel layout before following any of the key pointers.
    let mut seen = [false; N];
    for component in curves {
        let Some(slot) = seen.get_mut(component.channel as usize) else {
            return Err("a transform curve names a channel outside its target".into());
        };
        if *slot {
            return Err("a transform curve names a channel twice".into());
        }
        *slot = true;
    }
    let mut slots = [const { None }; N];
    for &component in curves {
        slots[component.channel as usize] = Some(curve(component)?);
    }
    Ok(slots)
}

fn target(value: DisunityTransformCurve) -> Result<CurveTarget, AbiError> {
    if value.curve_count == 0 {
        return Err("a transform curve has no channels".into());
    }
    if value.curves == 0 {
        return Err("a transform curve with curves has no curve pointer".into());
    }
    // SAFETY: The caller contract guarantees `curves` is aligned, live, and readable for `curve_count` records; the zero-address check above rejects null and count bounds the slice.
    let curves = unsafe {
        std::slice::from_raw_parts(
            value.curves as *const DisunityCurve,
            value.curve_count as usize,
        )
    };
    match value.target {
        0 => Ok(CurveTarget::Translation(channels(curves)?)),
        1 => Ok(CurveTarget::Rotation(channels(curves)?)),
        2 => Ok(CurveTarget::Scale(channels(curves)?)),
        _ => Err("a transform curve's target is not translation, rotation or scale".into()),
    }
}

fn transform_curve(value: DisunityTransformCurve) -> Result<TransformCurve, AbiError> {
    Ok(TransformCurve {
        path: path(value.path)?,
        target: target(value)?,
    })
}

/// A handle is one more than the world's dense id, so 0 always means none: the first
/// registered asset has handle 1.
fn clip_id(
    handle: u64,
) -> Result<worldrunner_world_simulation::animation::AnimationClipId, AbiError> {
    u32::try_from(
        handle
            .checked_sub(1)
            .ok_or_else(|| AbiError::from("a clip handle of 0 names no clip"))?,
    )
    .map(worldrunner_world_simulation::animation::AnimationClipId::from_u32)
    .map_err(|_| AbiError::from("a clip handle does not fit a clip id"))
}

fn controller_id(
    handle: u64,
) -> Result<worldrunner_world_simulation::animation::AnimatorControllerId, AbiError> {
    u32::try_from(
        handle
            .checked_sub(1)
            .ok_or_else(|| AbiError::from("a controller handle of 0 names no controller"))?,
    )
    .map(worldrunner_world_simulation::animation::AnimatorControllerId::from_u32)
    .map_err(|_| AbiError::from("a controller handle does not fit a controller id"))
}

fn handle_of(id: u32) -> u64 {
    u64::from(id) + 1
}

/// Registers a clip, writing its handle. `name` is a null-terminated byte string, `wrap`
/// is 0 for clamp, 1 for loop or 2 for ping-pong, and `curves` reads `curve_count`
/// transform curves. `unsupported` reads `unsupported_count` descriptions of curves the
/// clip holds that the world cannot play; each description is a null-terminated UTF-8
/// string naming its path, component type and property.
///
/// # Safety
/// `name`, each path and each unsupported description are readable through a terminating
/// zero. The transform, component, key and unsupported arrays must be readable for their
/// stated lengths until the call returns. A non-null `output` must be writable for one `u64`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animation_clip_register(
    world: u64,
    name: u64,
    length: f32,
    frame_rate: f32,
    wrap: u32,
    curves: *const DisunityTransformCurve,
    curve_count: u32,
    unsupported: *const DisunityUnsupportedCurve,
    unsupported_count: u32,
    output: *mut u64,
) -> DisunityResult {
    if output.is_null()
        || (curve_count > 0 && curves.is_null())
        || (unsupported_count > 0 && unsupported.is_null())
    {
        return DisunityResult::invalid_argument();
    }
    let wrap = match wrap {
        0 => WrapMode::Clamp,
        1 => WrapMode::Loop,
        2 => WrapMode::PingPong,
        _ => return DisunityResult::invalid_argument(),
    };
    let name = match path(name) {
        Ok(name) => name,
        Err(error) => return crate::abi::translate_error(Some(world), &error),
    };
    let raw = if curve_count == 0 {
        &[]
    } else {
        // SAFETY: The caller guarantees `curves` is aligned and live for `curve_count` records; the null check above rejects null and count bounds the slice.
        unsafe { std::slice::from_raw_parts(curves, curve_count as usize) }
    };
    let parsed: Result<Vec<TransformCurve>, AbiError> =
        raw.iter().map(|&value| transform_curve(value)).collect();
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return crate::abi::translate_error(Some(world), &error),
    };
    let raw_unsupported = if unsupported_count == 0 {
        &[]
    } else {
        // SAFETY: The caller guarantees `unsupported` is aligned and live for `unsupported_count` records; the null check above rejects null and count bounds the slice.
        unsafe { std::slice::from_raw_parts(unsupported, unsupported_count as usize) }
    };
    let parsed_unsupported: Result<Vec<String>, AbiError> = raw_unsupported
        .iter()
        .map(|&value| unsupported_description(value.text))
        .collect();
    let parsed_unsupported = match parsed_unsupported {
        Ok(parsed) => parsed,
        Err(error) => return crate::abi::translate_error(Some(world), &error),
    };
    mutate(world, |session| {
        let id = session.native.add_animation_clip(AnimationClip {
            name,
            length,
            frame_rate,
            wrap,
            curves: parsed,
            unsupported: parsed_unsupported,
        })?;
        // SAFETY: The caller provides one writable `output` and the null check above rejects null.
        unsafe { *output = handle_of(id.to_u32()) };
        Ok(())
    })
}

/// Registers a controller, writing its handle. `name` is a null-terminated byte string,
/// `states` reads `state_count` states, and `default_state` is one of their indices.
///
/// # Safety
/// `name` is readable through a terminating zero. `states` is readable for `state_count`
/// records until the call returns. A non-null `output` must be writable for one `u64`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animation_controller_register(
    world: u64,
    name: u64,
    states: *const DisunityControllerState,
    state_count: u32,
    default_state: u32,
    output: *mut u64,
) -> DisunityResult {
    if output.is_null() || (state_count > 0 && states.is_null()) {
        return DisunityResult::invalid_argument();
    }
    let name = match path(name) {
        Ok(name) => name,
        Err(error) => return crate::abi::translate_error(Some(world), &error),
    };
    let raw = if state_count == 0 {
        &[]
    } else {
        // SAFETY: The caller guarantees `states` is aligned and live for `state_count` records; the null check above rejects null and count bounds the slice.
        unsafe { std::slice::from_raw_parts(states, state_count as usize) }
    };
    let parsed: Result<Vec<ControllerState>, AbiError> = raw
        .iter()
        .map(|&value| {
            let clip = if value.clip == 0 {
                Ok(None)
            } else {
                clip_id(value.clip).map(Some)
            }?;
            Ok(ControllerState {
                short_name_hash: value.short_name_hash,
                full_path_hash: value.full_path_hash,
                clip,
                speed: value.speed,
            })
        })
        .collect();
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return crate::abi::translate_error(Some(world), &error),
    };
    mutate(world, |session| {
        let id = session.native.add_animator_controller(AnimatorController {
            name,
            states: parsed,
            default_state: default_state as usize,
        })?;
        // SAFETY: The caller provides one writable `output` and the null check above rejects null.
        unsafe { *output = handle_of(id.to_u32()) };
        Ok(())
    })
}

fn animator(session: &crate::store::Session, handle: u64) -> Result<ComponentHandle, AbiError> {
    component(session, handle)
}

/// Sets the controller an animator plays; `controller` is a registered controller
/// handle or 0 for none.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_controller_write(
    world: u64,
    handle: u64,
    controller: u64,
) -> DisunityResult {
    let controller = if controller == 0 {
        Ok(None)
    } else {
        controller_id(controller).map(Some)
    };
    let Ok(controller) = controller else {
        return DisunityResult::invalid_argument();
    };
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session.native.set_animator_controller(id, controller)?;
        Ok(())
    })
}

/// Plays a state of the animator's controller by its short or full-path hash at a
/// normalized time.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_play(
    world: u64,
    handle: u64,
    state_hash: i32,
    normalized_time: f32,
) -> DisunityResult {
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session
            .native
            .play_animator_state(id, state_hash, normalized_time)?;
        Ok(())
    })
}

/// Plays a state of the animator's controller by its short or full-path hash at a
/// time in seconds.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_play_fixed(
    world: u64,
    handle: u64,
    state_hash: i32,
    fixed_time: f32,
) -> DisunityResult {
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session
            .native
            .play_animator_state_in_fixed_time(id, state_hash, fixed_time)?;
        Ok(())
    })
}

/// Whether the animator's controller has a state with this short or full-path hash.
///
/// # Safety
/// A non-null `output` must be writable for one `u32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animator_has_state(
    world: u64,
    handle: u64,
    state_hash: i32,
    output: *mut u32,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |session| {
        let id = animator(session, handle)?;
        // SAFETY: The caller provides one writable `output` and the null check above rejects null.
        unsafe { *output = u32::from(session.native.animator_has_state(id, state_hash)?) };
        Ok(())
    })
}

/// Sets an animator's speed, which multiplies every state's speed.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_speed_write(
    world: u64,
    handle: u64,
    speed: f32,
) -> DisunityResult {
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session.native.set_animator_speed(id, speed)?;
        Ok(())
    })
}

/// Reads an animator's speed.
///
/// # Safety
/// A non-null `output` must be writable for one `f32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animator_speed_read(
    world: u64,
    handle: u64,
    output: *mut f32,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |session| {
        let id = animator(session, handle)?;
        // SAFETY: The caller provides one writable `output` and the null check above rejects null.
        unsafe { *output = session.native.animator_speed(id)? };
        Ok(())
    })
}

/// Pauses an animator without changing its speed or state time.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_pause(world: u64, handle: u64) -> DisunityResult {
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session.native.pause_animator(id)?;
        Ok(())
    })
}

/// Resumes an animator at its current state time.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_animator_resume(world: u64, handle: u64) -> DisunityResult {
    mutate(world, |session| {
        let id = animator(session, handle)?;
        session.native.resume_animator(id)?;
        Ok(())
    })
}

/// Reads an animator's current state. `present` is 0 when it plays no controller.
///
/// # Safety
/// `output` is writable for one state record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animator_state_read(
    world: u64,
    handle: u64,
    output: *mut DisunityAnimatorState,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |session| {
        let id = animator(session, handle)?;
        let value = match session.native.animator_state(id)? {
            None => DisunityAnimatorState::default(),
            Some(state) => DisunityAnimatorState {
                present: 1,
                short_name_hash: state.short_name_hash,
                full_path_hash: state.full_path_hash,
                clip: state.clip.map_or(0, |clip| handle_of(clip.to_u32())),
                time: state.time,
                normalized_time: state.normalized_time,
                length: state.length,
                looping: u32::from(state.looping),
                speed: state.speed,
            },
        };
        // SAFETY: The caller provides one writable `output` record and the null check above rejects null.
        unsafe { *output = value };
        Ok(())
    })
}

/// Reads how many diagnostics the animator's last evaluation recorded.
///
/// # Safety
/// `output` is writable for one count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_animator_diagnostics_count(
    world: u64,
    handle: u64,
    output: *mut u32,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |session| {
        let id = animator(session, handle)?;
        let count = u32::try_from(session.native.animator_diagnostics(id)?.len())
            .map_err(|_| AbiError::from("the diagnostic count does not fit a u32"))?;
        // SAFETY: The caller provides one writable `output` and the null check above rejects null.
        unsafe { *output = count };
        Ok(())
    })
}
