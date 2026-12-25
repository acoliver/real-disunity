use super::*;
use crate::cpu_profile::CpuProfile;
use std::{cell::RefCell, rc::Rc};
use worldrunner_render_gpu::{configuration::ConfigurationError, flight::FrameAdmission};

struct Driver(u64);

impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        self.0 += 1;
        CpuProfile::start_update(self.0);
        if self.0 == 1 {
            drop(CpuProfile::budget_recovery().unwrap());
        }
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if matches!(event, RetainedEvent::RenderedOffscreen { .. }) {
            CpuProfile::complete_update();
        }
        Ok(())
    }
}

fn refuse(session: &mut Session<'_>) {
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 7));
    let error = ViewerError::Configuration(ConfigurationError::Budget {
        required: 10,
        budget: 9,
    });
    assert!(session.frame_output(Err(error)).unwrap().is_none());
    assert!(!session.pending);
    assert_eq!(session.frame, 0);
}

fn submit(session: &mut Session<'_>) {
    assert!(matches!(
        session.frame_output(Ok(Some(FrameOutput::Offscreen))),
        Ok(Some(FrameOutput::Offscreen))
    ));
    session
        .notify(&RetainedEvent::RenderedOffscreen {
            frame: session.frame,
        })
        .unwrap();
}

#[test]
fn refusal_discards_both_old_statuses_before_the_next_submission() {
    let updates = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&updates);
    let _profile = CpuProfile::begin_updates(move |update| {
        let details: Vec<_> = update
            .rows
            .iter()
            .filter_map(|row| row.detail.clone())
            .collect();
        output.borrow_mut().push((update.frame, details));
    })
    .unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    let flight = FrameAdmission::new(2).unwrap();
    CpuProfile::with_tick(&flight, || session.tick()).unwrap();
    refuse(&mut session);
    assert!(updates.borrow().is_empty());
    CpuProfile::with_tick(&flight, || session.tick()).unwrap();
    submit(&mut session);
    assert_eq!(
        *updates.borrow(),
        [(2, vec!["prior_submission=none_pending".to_owned()])]
    );
}

#[test]
fn refusal_abandons_the_gap_even_if_a_later_capture_completes() {
    let _profile = CpuProfile::begin_updates(|_| panic!("refused frame emitted")).unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    CpuProfile::with_tick(&FrameAdmission::new(2).unwrap(), || session.tick()).unwrap();
    refuse(&mut session);
    CpuProfile::complete_update();
}

#[test]
fn backpressure_keeps_both_statuses_until_submission() {
    let frames = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&frames);
    let _profile = CpuProfile::begin_updates(move |update| {
        let statuses: Vec<_> = update
            .rows
            .iter()
            .filter_map(|row| row.detail.as_deref())
            .collect();
        assert_eq!(
            statuses,
            [
                "budget_submission=none_pending",
                "prior_submission=none_pending"
            ]
        );
        output.borrow_mut().push(update.frame);
    })
    .unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    CpuProfile::with_tick(&FrameAdmission::new(2).unwrap(), || session.tick()).unwrap();
    assert!(session.frame_output(Ok(None)).unwrap().is_none());
    assert!(session.pending && frames.borrow().is_empty());
    submit(&mut session);
    assert_eq!(*frames.borrow(), [1]);
}
