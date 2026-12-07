//! Host input into the same native world managed `Input` reads.
use std::time::Duration;

use crate::{DisunityHost, HostError, native};
use worldrunner_world_simulation::{PointerButton, PointerEvent, PointerWheel};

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
