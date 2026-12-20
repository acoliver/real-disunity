//! A windowed session draws on the render thread, as the windowless one does.
use super::{RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick};
use crate::ViewerStart;
use std::time::{Duration, Instant};

const FRAMES: usize = 3;

struct Watch {
    deadline: Instant,
    /// The name of the thread that drew each presented frame.
    threads: Vec<Option<String>>,
}

impl RetainedDriver for Watch {
    fn update(&mut self, _host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
        if Instant::now() > self.deadline {
            return Err("no frames were presented".into());
        }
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
        if self.threads.len() == FRAMES {
            host.request_exit();
        }
        Ok(())
    }
}

#[test]
fn a_windowed_session_draws_and_presents_on_the_render_thread() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let start = ViewerStart::x11_any_thread_for_test().unwrap();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut watch = Watch {
        deadline: Instant::now() + Duration::from_secs(30),
        threads: Vec::new(),
    };
    host.run(start, &mut watch).unwrap();
    assert_eq!(watch.threads, vec![Some("render".to_owned()); FRAMES]);
}
