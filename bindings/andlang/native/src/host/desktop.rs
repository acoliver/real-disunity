use std::time::Duration;
use worldrunner::scene::viewer::{
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick, ViewerStart,
};

use crate::{Frame, Sounds};

use super::input::InputState;

const TICKS_PER_SECOND: u128 = 60;
const TICK_UNITS: u128 = 1_000_000_000;
const MAX_CATCH_UP_TICKS: u128 = 5;

struct DesktopDriver {
    client: crate::Client,
    frame: Frame,
    pending_sounds: Option<Sounds>,
    audio: crate::audio::Audio,
    input: InputState,
    scaled_remainder: u128,
    completed_ticks: u64,
    tick_limit: Option<u64>,
    initial_exit: bool,
    shown_widgets: Option<Vec<crate::Widget>>,
    shown_size: Option<[u32; 2]>,
}

impl DesktopDriver {
    fn new(
        client: crate::Client,
        frame: Frame,
        sounds: Sounds,
        tick_limit: Option<u64>,
        initial_exit: bool,
    ) -> Self {
        Self {
            client,
            frame,
            pending_sounds: Some(sounds),
            audio: crate::audio::Audio::default(),
            input: InputState::default(),
            scaled_remainder: 0,
            completed_ticks: 0,
            tick_limit,
            initial_exit,
            shown_widgets: None,
            shown_size: None,
        }
    }

    fn catch_up_steps(&mut self, elapsed: Duration) -> i32 {
        self.scaled_remainder = self
            .scaled_remainder
            .saturating_add(elapsed.as_nanos().saturating_mul(TICKS_PER_SECOND));
        let due = self.scaled_remainder / TICK_UNITS;
        let steps = due.min(MAX_CATCH_UP_TICKS);
        if due > MAX_CATCH_UP_TICKS {
            self.scaled_remainder %= TICK_UNITS;
        } else {
            self.scaled_remainder -= steps * TICK_UNITS;
        }
        self.completed_ticks = self.completed_ticks.saturating_add(steps as u64);
        steps as i32
    }

    fn update_frame(&mut self, host: &mut RetainedHost, steps: i32) -> Result<bool, String> {
        let (next, sounds, exit) = if self.initial_exit {
            (self.frame.clone(), Sounds::default(), true)
        } else {
            self.client
                .frame(steps, self.input.held(), self.input.pressed(steps > 0))?
        };
        if exit {
            return Ok(true);
        }
        crate::scene::update(host, &self.frame, &next)?;
        let size = host.size();
        if self.shown_widgets.as_deref() != Some(next.ui.as_slice())
            || self.shown_size != Some(size)
        {
            crate::ui::show(host, &next.ui)?;
            self.shown_widgets = Some(next.ui.clone());
            self.shown_size = Some(size);
        }
        if let Some(initial) = self.pending_sounds.take() {
            self.audio.apply(host, initial)?;
        }
        self.audio.apply(host, sounds)?;
        self.frame = next;
        Ok(exit)
    }
}

impl RetainedDriver for DesktopDriver {
    fn update(&mut self, host: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        let steps = if self.initial_exit {
            0
        } else {
            self.catch_up_steps(tick.dt)
        };
        let exit = self.update_frame(host, steps)?;
        if self.initial_exit
            || exit
            || self
                .tick_limit
                .is_some_and(|limit| self.completed_ticks >= limit)
        {
            host.request_exit();
        }
        Ok(())
    }

    fn event(
        &mut self,
        _host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::AudioFinished { voice } = event {
            self.audio.finished(voice);
        }
        if let RetainedEvent::Input(input) = event {
            self.input.event(input);
        }
        Ok(())
    }
}

pub(crate) fn run(
    client: crate::Client,
    title: &str,
    size: [u32; 2],
    tick_limit: Option<u64>,
) -> Result<(), String> {
    let mut client = client;
    let (frame, sounds, exit) = client.frame(0, 0, 0)?;
    let host = crate::scene::create(&frame, title, size[0], size[1])?;
    let mut driver = DesktopDriver::new(client, frame, sounds, tick_limit, exit);
    let start = ViewerStart::new().map_err(|error| error.to_string())?;
    host.run(start, &mut driver)
        .map_err(|error| error.to_string())
}
