use worldrunner::scene::viewer::RetainedInput;

#[derive(Default)]
pub(crate) struct InputState {
    held: i32,
    pressed: i32,
}

impl InputState {
    pub(crate) fn event(&mut self, input: &RetainedInput) {
        match input {
            RetainedInput::Key {
                key,
                pressed,
                repeat,
                ..
            } => self.key(key, *pressed, *repeat),
            RetainedInput::Focused(false) => self.held = 0,
            _ => {}
        }
    }

    pub(crate) fn held(&self) -> i32 {
        self.held
    }

    pub(crate) fn pressed(&mut self, has_steps: bool) -> i32 {
        if has_steps {
            std::mem::take(&mut self.pressed)
        } else {
            0
        }
    }

    fn key(&mut self, key: &str, is_pressed: bool, repeat: bool) {
        let Some(mask) = key_mask(key) else {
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

pub(crate) fn key_mask(key: &str) -> Option<i32> {
    Some(match key {
        "arrowup" | "up" => 1,
        "arrowdown" | "down" => 2,
        "arrowleft" | "left" => 4,
        "arrowright" | "right" => 8,
        "enter" => 16,
        "escape" => 32,
        "space" => 64,
        "w" => 128,
        "s" => 256,
        "p" => 512,
        "q" => 1024,
        "m" => 2048,
        "r" => 4096,
        "tab" => 8192,
        "f1" => 16_384,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{InputState, RetainedInput};
    use worldrunner::scene::viewer::{LogicalKey, PhysicalKey};

    fn key(name: &str, pressed: bool, repeat: bool) -> RetainedInput {
        RetainedInput::Key {
            key: name.into(),
            logical: LogicalKey::Character(name.into()),
            physical: PhysicalKey::Unidentified(
                worldrunner::scene::viewer::NativeKeyCode::Unidentified,
            ),
            pressed,
            repeat,
        }
    }

    #[test]
    fn desktop_input_tracks_held_state_and_only_new_press_edges() {
        let mut input = InputState::default();
        input.event(&key("enter", true, false));
        input.event(&key("enter", true, true));
        assert_eq!(input.held(), 16);
        assert_eq!(input.pressed(true), 16);
        assert_eq!(input.pressed(true), 0);

        input.event(&key("enter", false, false));
        assert_eq!(input.held(), 0);
    }
}
