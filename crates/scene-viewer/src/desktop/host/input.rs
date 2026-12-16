use crate::RetainedInput;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct InputState {
    key_masks: BTreeMap<String, i32>,
    held: i32,
    pressed: i32,
}

impl InputState {
    pub(super) fn new(keys: &BTreeMap<String, i32>) -> Self {
        let mut key_masks = BTreeMap::new();
        for (key, mask) in keys {
            key_masks.entry(normalize_key(key)).or_insert(*mask);
        }
        Self {
            key_masks,
            ..Self::default()
        }
    }

    pub(super) fn event(&mut self, input: &RetainedInput) {
        match input {
            RetainedInput::Key {
                key,
                pressed,
                repeat,
                ..
            } => {
                self.key(key, *pressed, *repeat);
            }
            RetainedInput::Focused(false) => {
                self.held = 0;
                self.pressed = 0;
            }
            _ => {}
        }
    }

    pub(super) fn held(&self) -> i32 {
        self.held
    }

    pub(super) fn pressed(&mut self, has_steps: bool) -> i32 {
        if has_steps {
            std::mem::take(&mut self.pressed)
        } else {
            0
        }
    }

    fn key(&mut self, key: &str, is_pressed: bool, repeat: bool) {
        let Some(mask) = self.key_masks.get(&normalize_key(key)).copied() else {
            return;
        };
        if is_pressed {
            if self.held & mask == 0 && !repeat {
                self.pressed |= mask;
            }
            self.held |= mask;
        } else {
            self.held &= !mask;
        }
    }
}

pub(super) fn normalize_key(key: &str) -> String {
    let normalized = key.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        _ => normalized,
    }
}

#[cfg(test)]
mod tests {
    use super::InputState;
    use crate::{LogicalKey, NativeKeyCode, PhysicalKey, RetainedInput};
    use std::collections::BTreeMap;

    fn key(name: &str, pressed: bool, repeat: bool) -> RetainedInput {
        RetainedInput::Key {
            key: name.into(),
            logical: LogicalKey::Character(name.into()),
            physical: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            pressed,
            repeat,
        }
    }

    #[test]
    fn input_uses_supplied_key_masks_and_tracks_press_edges() {
        let keys = BTreeMap::from([("up".into(), 256)]);
        let mut input = InputState::new(&keys);
        input.event(&key("ArrowUp", true, false));
        input.event(&key("arrowup", true, true));
        assert_eq!(input.held(), 256);
        assert_eq!(input.pressed(true), 256);
        assert_eq!(input.pressed(true), 0);
        input.event(&key("arrowup", false, false));
        assert_eq!(input.held(), 0);
    }
}
