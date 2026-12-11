//! Host input into the same native world managed `Input` reads.
use std::time::Duration;

use crate::{DisunityHost, HostError, native};
use worldrunner_world_simulation::{PointerButton, PointerEvent, PointerWheel, TextInput};

impl DisunityHost {
    /// Queues a key transition at `timestamp` of simulated time. `key` is the managed
    /// `KeyCode` value. Timestamps must not decrease and must follow the last advanced frame.
    pub fn push_key(
        &mut self,
        timestamp: Duration,
        key: u16,
        pressed: bool,
    ) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        type Push = unsafe extern "C" fn(u64, u64, u64, u32, u32, f32) -> native::DisunityResult;
        // The image stays loaded for the host's lifetime; its scalar ABI is generated.

        let push: Push = unsafe {
            *self
                ._library
                .get(b"disunity_input_push\0")
                .map_err(|_| HostError::MissingSymbol("disunity_input_push".into()))?
        };
        let nanos = u64::try_from(timestamp.as_nanos()).map_err(|_| HostError::Abi(2))?;
        let value = if pressed { 1.0 } else { 0.0 };
        let result = unsafe { push(world, nanos, 1_000_000_000, 0, u32::from(key), value) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }
}

impl DisunityHost {
    /// Queues a focus transition into the world's ordinary input stream.
    pub fn push_focus(&mut self, timestamp: Duration, focused: bool) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        type Push = unsafe extern "C" fn(u64, u64, u64, u32, u32, f32) -> native::DisunityResult;
        let push: Push = unsafe {
            *self
                ._library
                .get(b"disunity_input_push\0")
                .map_err(|_| HostError::MissingSymbol("disunity_input_push".into()))?
        };
        let nanos = u64::try_from(timestamp.as_nanos()).map_err(|_| HostError::Abi(2))?;
        let result = unsafe { push(world, nanos, 1_000_000_000, 2, 0, f32::from(focused)) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }
}

impl DisunityHost {
    /// Queues a pointer event into the world's shared native input stream.
    pub fn push_pointer(
        &mut self,
        timestamp: Duration,
        event: PointerEvent,
    ) -> Result<(), HostError> {
        let (kind, code, x, y) = pointer_payload(event)?;
        let world = self.world.ok_or(HostError::NoWorld)?;
        type Push =
            unsafe extern "C" fn(u64, u64, u64, u32, u32, f64, f64) -> native::DisunityResult;
        let push: Push = unsafe {
            *self
                ._library
                .get(b"disunity_input_pointer_push\0")
                .map_err(|_| HostError::MissingSymbol("disunity_input_pointer_push".into()))?
        };
        let nanos = u64::try_from(timestamp.as_nanos()).map_err(|_| HostError::Abi(2))?;
        let result = unsafe { push(world, nanos, 1_000_000_000, kind, code, x, y) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }
}

fn pointer_payload(event: PointerEvent) -> Result<(u32, u32, f64, f64), HostError> {
    match event {
        PointerEvent::Moved([x, y]) => Ok((0, 0, x, y)),
        PointerEvent::Button { button, pressed } => {
            let code = match button {
                PointerButton::Left => 0,
                PointerButton::Right => 1,
                PointerButton::Middle => 2,
                _ => return Err(HostError::Abi(2)),
            };
            Ok((1, code, f64::from(pressed), 0.0))
        }
        PointerEvent::Wheel(PointerWheel::Lines([x, y])) => Ok((2, 0, x, y)),
        PointerEvent::Wheel(PointerWheel::Pixels([x, y])) => Ok((3, 0, x, y)),
        PointerEvent::Cancel => Ok((4, 0, 0.0, 0.0)),
    }
}

/// A text observation as the native text exports take it.
#[derive(Debug, PartialEq, Eq)]
enum TextPayload<'a> {
    /// `disunity_input_text_push`: a kind and its text (empty for kinds that carry none).
    Kind(u32, &'a str),
    /// `disunity_input_preedit_push`: the preedit and its UTF-8 byte cursor.
    Preedit(&'a str, Option<[u32; 2]>),
    /// Not expressible natively: a cursor offset beyond u32.
    Invalid,
}

fn text_payload(text: &TextInput) -> TextPayload<'_> {
    match text {
        TextInput::Enabled => TextPayload::Kind(0, ""),
        TextInput::Preedit { text, cursor } => match cursor {
            None => TextPayload::Preedit(text, None),
            Some((start, end)) => match (u32::try_from(*start), u32::try_from(*end)) {
                (Ok(start), Ok(end)) => TextPayload::Preedit(text, Some([start, end])),
                _ => TextPayload::Invalid,
            },
        },
        TextInput::Commit(text) => TextPayload::Kind(2, text),
        TextInput::Cancel => TextPayload::Kind(3, ""),
        TextInput::Disabled => TextPayload::Kind(4, ""),
    }
}

impl DisunityHost {
    /// Queues committed text or an IME observation into the world's input stream, where managed
    /// `Input.inputString` and `Input.compositionString` read it.
    pub fn push_text(&mut self, timestamp: Duration, text: &TextInput) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let nanos = u64::try_from(timestamp.as_nanos()).map_err(|_| HostError::Abi(2))?;
        let result = match text_payload(text) {
            TextPayload::Kind(kind, text) => {
                type Push = unsafe extern "C" fn(
                    u64,
                    u64,
                    u64,
                    u32,
                    *const u8,
                    u32,
                ) -> native::DisunityResult;
                let push: Push = unsafe { *self.symbol(b"disunity_input_text_push\0")? };
                let length = u32::try_from(text.len()).map_err(|_| HostError::Abi(2))?;
                unsafe { push(world, nanos, 1_000_000_000, kind, text.as_ptr(), length) }
            }
            TextPayload::Preedit(text, cursor) => {
                type Push = unsafe extern "C" fn(
                    u64,
                    u64,
                    u64,
                    *const u8,
                    u32,
                    *const u32,
                ) -> native::DisunityResult;
                let push: Push = unsafe { *self.symbol(b"disunity_input_preedit_push\0")? };
                let length = u32::try_from(text.len()).map_err(|_| HostError::Abi(2))?;
                let cursor = cursor
                    .as_ref()
                    .map_or(std::ptr::null(), |pair| pair.as_ptr());
                unsafe { push(world, nanos, 1_000_000_000, text.as_ptr(), length, cursor) }
            }
            TextPayload::Invalid => return Err(HostError::Abi(2)),
        };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }

    /// Looks up an export of the loaded engine library by its NUL-terminated name.
    unsafe fn symbol<T>(&self, name: &[u8]) -> Result<libloading::Symbol<'_, T>, HostError> {
        unsafe { self._library.get(name) }.map_err(|_| {
            HostError::MissingSymbol(String::from_utf8_lossy(&name[..name.len() - 1]).into_owned())
        })
    }
}

impl DisunityHost {
    pub fn set_screen(&self, width: u32, height: u32) -> Result<(), HostError> {
        let Some(set_screen) = self.bridge.set_screen else {
            return Ok(());
        };
        let result = unsafe { set_screen(width, height) };
        if result == 0 {
            Ok(())
        } else {
            Err(HostError::Managed(self.bridge.failure()))
        }
    }

    pub fn input_time(&self) -> Result<Duration, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        type Clock =
            unsafe extern "C" fn(u64, *mut native::DisunityClock) -> native::DisunityResult;
        let clock: Clock = unsafe {
            *self
                ._library
                .get(b"disunity_world_clock\0")
                .map_err(|_| HostError::MissingSymbol("disunity_world_clock".into()))?
        };
        let mut value = native::DisunityClock::default();
        let result = unsafe { clock(world, &mut value) };
        if result.code != 0 {
            return Err(self.native_error(result));
        }
        if !value.time.is_finite() || value.time < 0.0 {
            return Err(HostError::Abi(2));
        }
        Ok(Duration::from_secs_f64(value.time))
    }
}

#[cfg(test)]
mod text_tests {
    use super::{TextPayload, text_payload};
    use worldrunner_world_simulation::TextInput;

    #[test]
    fn each_text_observation_maps_to_its_native_kind_text_and_cursor() {
        let preedit = TextInput::Preedit {
            text: "ローマ".into(),
            cursor: Some((0, 9)),
        };
        assert_eq!(
            text_payload(&preedit),
            TextPayload::Preedit("ローマ", Some([0, 9]))
        );
        let bare = TextInput::Preedit {
            text: "x".into(),
            cursor: None,
        };
        assert_eq!(text_payload(&bare), TextPayload::Preedit("x", None));
        assert_eq!(
            text_payload(&TextInput::Commit("Rö".into())),
            TextPayload::Kind(2, "Rö")
        );
        assert_eq!(text_payload(&TextInput::Enabled), TextPayload::Kind(0, ""));
        assert_eq!(text_payload(&TextInput::Cancel), TextPayload::Kind(3, ""));
        assert_eq!(text_payload(&TextInput::Disabled), TextPayload::Kind(4, ""));
    }

    #[test]
    fn a_cursor_beyond_the_native_offset_range_is_refused_before_the_world_sees_it() {
        let far = TextInput::Preedit {
            text: "a".into(),
            cursor: Some((0, usize::MAX)),
        };
        assert_eq!(text_payload(&far), TextPayload::Invalid);
    }
}
