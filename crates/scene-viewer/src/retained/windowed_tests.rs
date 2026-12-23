//! A windowed session draws on the render thread, as the windowless one does. A process makes one
//! event loop, so this runs on the event loop the renderer tests share.
use super::{
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick, Session,
};
use crate::RetainedInput;
use crate::app::UserEvent;
use std::time::Duration;
use winit::event_loop::EventLoop;

const FRAMES: usize = 3;

struct Watch {
    /// The name of the thread that drew each presented frame.
    threads: Vec<Option<String>>,
    /// Whether the render thread has lost its surface, once, after its first presented frame.
    lost: bool,
    /// Whether main has handed the render thread a replacement surface.
    recreated: bool,
    /// Frames presented after the replacement.
    presented_since_recreation: usize,
    /// Whether each drain the session installed was attached to a render thread, in order.
    drains: Vec<bool>,
    /// The drain installed last, which a synchronous game flush would wait on.
    drain: crate::RenderDrain,
    /// Whether a flush-style drain from main returned while the render thread was running.
    drained_mid_session: bool,
}

impl RetainedDriver for Watch {
    fn update(&mut self, _host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
        Ok(())
    }

    fn render_thread_drain(&mut self, drain: crate::RenderDrain) {
        self.drains.push(drain.is_attached());
        self.drain = drain;
    }

    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        match event {
            RetainedEvent::Input(RetainedInput::SurfaceRecreated) => self.recreated = true,
            RetainedEvent::Presented { .. } => self.presented(host)?,
            _ => {}
        }
        Ok(())
    }
}

impl Watch {
    fn presented(&mut self, host: &mut RetainedEventHost<'_>) -> Result<(), String> {
        // The surface is lost once: the next drawable the render thread acquires reports it.
        let lose = !self.lost;
        self.lost = true;
        let probed = host.host.remote.as_mut().map(|remote| {
            remote.call(move |renderer| {
                if lose {
                    renderer.lose_surface_on_next_acquire();
                }
                std::thread::current().name().map(str::to_owned)
            })
        });
        let thread = match probed {
            Some(Ok((frames, name))) => {
                host.host.take_all(frames);
                name
            }
            Some(Err(error)) => return Err(error.to_string()),
            None => None,
        };
        self.threads.push(thread);
        if !self.drained_mid_session {
            // What a synchronous game flush does: wait for the frames sent so far.
            self.drain.drain().map_err(|error| error.to_string())?;
            self.drained_mid_session = true;
        }
        if self.recreated {
            self.presented_since_recreation += 1;
            if self.presented_since_recreation >= FRAMES {
                host.request_exit();
            }
        }
        Ok(())
    }
}

pub(crate) fn a_windowed_session_draws_and_presents_on_the_render_thread(
    event_loop: &mut EventLoop<UserEvent>,
) {
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut watch = Watch {
        threads: Vec::new(),
        lost: false,
        recreated: false,
        presented_since_recreation: 0,
        drains: Vec::new(),
        drain: crate::RenderDrain::none(),
        drained_mid_session: false,
    };
    crate::app::pump_for_test(
        event_loop,
        Box::new(Session::new(host, &mut watch)),
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(watch.threads.len() >= FRAMES);
    assert!(
        watch
            .threads
            .iter()
            .all(|name| name.as_deref() == Some("render"))
    );
    assert!(
        watch.recreated,
        "main handed the render thread a replacement surface"
    );
    assert!(watch.presented_since_recreation >= FRAMES);
    assert_eq!(
        watch.drains,
        [true, false],
        "the session attaches the render thread's drain at start and detaches it at the end"
    );
    assert!(
        watch.drained_mid_session,
        "a flush from main waited on the running render thread"
    );
}
