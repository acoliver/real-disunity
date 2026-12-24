use super::args::Options;
use super::input::InputState;
use crate::{
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick, ViewerStart,
};
use std::time::Duration;

const TICK_UNITS: u128 = 1_000_000_000;
const MAX_CATCH_UP_TICKS: u128 = 5;

struct DesktopDriver<'a> {
    application: &'a mut dyn crate::desktop::Application,
    frame: crate::desktop::Frame,
    pending_sounds: Option<crate::desktop::Sounds>,
    audio: crate::desktop::audio::Audio,
    input: InputState,
    hz: u32,
    scaled_remainder: u128,
    completed_ticks: u64,
    tick_limit: Option<u64>,
    initial_exit: bool,
    canvas: [i32; 2],
    shown_size: Option<[u32; 2]>,
}

impl DesktopDriver<'_> {
    fn catch_up_steps(&mut self, elapsed: Duration) -> i32 {
        self.scaled_remainder = self
            .scaled_remainder
            .saturating_add(elapsed.as_nanos().saturating_mul(u128::from(self.hz)));
        let due = self.scaled_remainder / TICK_UNITS;
        let remaining = self.tick_limit.map_or(u128::MAX, |limit| {
            u128::from(limit.saturating_sub(self.completed_ticks))
        });
        let steps = due.min(MAX_CATCH_UP_TICKS).min(remaining);
        self.scaled_remainder %= TICK_UNITS;
        self.completed_ticks = self
            .completed_ticks
            .saturating_add(u64::try_from(steps).expect("catch-up steps fit u64"));
        i32::try_from(steps).expect("catch-up steps fit i32")
    }

    fn update_frame(&mut self, host: &mut RetainedHost, steps: i32) -> Result<bool, String> {
        let (next, sounds, exit) =
            self.application
                .frame(steps, self.input.held(), self.input.pressed(steps > 0))?;
        if exit {
            return Ok(true);
        }
        crate::desktop::scene::update(host, &self.frame, &next)?;
        let size = host.size();
        if self.frame.ui != next.ui || self.shown_size != Some(size) {
            crate::desktop::ui::show(host, &next.ui, self.canvas)?;
            self.shown_size = Some(size);
        }
        if let Some(initial) = self.pending_sounds.take() {
            self.audio.apply(host, initial)?;
        }
        self.audio.apply(host, sounds)?;
        self.frame = next;
        Ok(false)
    }
}

impl RetainedDriver for DesktopDriver<'_> {
    fn update(&mut self, host: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        if self.initial_exit {
            host.request_exit();
            return Ok(());
        }
        let steps = self.catch_up_steps(tick.dt);
        let exit = self.update_frame(host, steps)?;
        if exit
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
        match event {
            RetainedEvent::AudioFinished { voice } => self.audio.finished(voice),
            RetainedEvent::Input(input) => self.input.event(input),
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn run(
    application: &mut dyn crate::desktop::Application,
    title: &str,
    options: &Options,
) -> Result<(), String> {
    let (frame, sounds, exit) = application.frame(0, 0, 0)?;
    let host = crate::desktop::scene::create(&frame, title, options.size[0], options.size[1])?;
    let input = InputState::new(&frame.setup.keys);
    let mut driver = DesktopDriver {
        application,
        canvas: frame.setup.canvas,
        frame,
        pending_sounds: Some(sounds),
        audio: crate::desktop::audio::Audio::default(),
        input,
        hz: options.hz,
        scaled_remainder: 0,
        completed_ticks: 0,
        tick_limit: options.ticks,
        initial_exit: exit,

        shown_size: None,
    };
    let start = ViewerStart::new().map_err(|error| error.to_string())?;
    host.run(start, &mut driver)
        .map_err(|error| error.to_string())
}
