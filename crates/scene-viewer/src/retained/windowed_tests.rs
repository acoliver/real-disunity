//! A windowed session draws on the render thread, as the windowless one does. A process makes one
//! event loop, so this runs on the event loop the renderer tests share.
use super::{RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick, Session};
use crate::app::UserEvent;
use std::time::Duration;
use winit::event_loop::EventLoop;

const FRAMES: usize = 3;

struct Watch {
    /// The name of the thread that drew each presented frame.
    threads: Vec<Option<String>>,
}

impl RetainedDriver for Watch {
    fn update(&mut self, _host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
        Ok(())
    }

    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if !matches!(event, RetainedEvent::Presented { .. }) {
            return Ok(());
        }
        let probed = host.host.remote.as_mut().map(|remote| {
            remote.call(|_| std::thread::current().name().map(str::to_owned))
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
        if self.threads.len() >= FRAMES {
            host.request_exit();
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
    };
    crate::app::pump_for_test(
        event_loop,
        Box::new(Session::new(host, &mut watch)),
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(watch.threads.len() >= FRAMES);
    assert!(watch.threads.iter().all(|name| name.as_deref() == Some("render")));
}
