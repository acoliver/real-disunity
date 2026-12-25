pub(super) const COHORT_LEN: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UpdateKind {
    World,
    Ui,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QueuedUpdate {
    pub(super) generation: u64,
    pub(super) kind: UpdateKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CaptureWaiter {
    pub(super) id: u64,
    pub(super) generation: u64,
    pub(super) requires_pages: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AdmissionState {
    pub(super) accepted: u64,
    pub(super) ready: u64,
    pub(super) published: u64,
    pub(super) queue: Vec<QueuedUpdate>,
    pub(super) captures_waiting: Vec<CaptureWaiter>,
    pub(super) capture_events: usize,
}

pub(super) fn clean_startup(state: &AdmissionState) -> bool {
    state.accepted == 0
        && state.ready == 0
        && state.published == 0
        && state.queue.is_empty()
        && state.captures_waiting.is_empty()
        && state.capture_events == 0
}

pub(super) fn expected_world_ui_queue(state: &AdmissionState, expected_generation: u64) -> bool {
    expected_generation >= COHORT_LEN
        && state.accepted == expected_generation
        && state.ready == 0
        && state.published == 0
        && state.queue
            == [
                QueuedUpdate {
                    generation: expected_generation - 1,
                    kind: UpdateKind::World,
                },
                QueuedUpdate {
                    generation: expected_generation,
                    kind: UpdateKind::Ui,
                },
            ]
}

pub(super) fn request_at_generation<T>(
    requested: u64,
    expected: u64,
    request: impl FnOnce() -> T,
) -> Result<T, (u64, u64)> {
    if requested != expected {
        return Err((requested, expected));
    }
    Ok(request())
}

fn published_before_take(
    state: &AdmissionState,
    capture: CaptureWaiter,
    expected_generation: u64,
) -> bool {
    state.accepted == expected_generation
        && state.ready == expected_generation
        && state.published == expected_generation
        && state.queue.is_empty()
        && state.captures_waiting == [capture]
        && state.capture_events == 0
        && capture.generation == expected_generation
        && !capture.requires_pages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean() -> AdmissionState {
        AdmissionState {
            accepted: 0,
            ready: 0,
            published: 0,
            queue: vec![],
            captures_waiting: vec![],
            capture_events: 0,
        }
    }

    fn queued() -> AdmissionState {
        AdmissionState {
            accepted: 2,
            ready: 0,
            published: 0,
            queue: vec![
                QueuedUpdate {
                    generation: 1,
                    kind: UpdateKind::World,
                },
                QueuedUpdate {
                    generation: 2,
                    kind: UpdateKind::Ui,
                },
            ],
            captures_waiting: vec![],
            capture_events: 0,
        }
    }

    #[test]
    fn clean_startup_requires_all_initial_readiness_dimensions_and_empty_capture_waiters() {
        assert!(clean_startup(&clean()));
        for dirty in [
            AdmissionState {
                accepted: 1,
                ..clean()
            },
            AdmissionState {
                ready: 1,
                ..clean()
            },
            AdmissionState {
                published: 1,
                ..clean()
            },
            AdmissionState {
                queue: vec![QueuedUpdate {
                    generation: 1,
                    kind: UpdateKind::World,
                }],
                ..clean()
            },
            AdmissionState {
                captures_waiting: vec![CaptureWaiter {
                    id: 0,
                    generation: 0,
                    requires_pages: false,
                }],
                ..clean()
            },
            AdmissionState {
                capture_events: 1,
                ..clean()
            },
        ] {
            assert!(
                !clean_startup(&dirty),
                "dirty state was accepted: {dirty:?}"
            );
        }
    }

    #[test]
    fn wrong_generation_one_is_rejected_without_issuing_a_capture_request() {
        let initial = clean();
        let requested = 1;
        let expected = initial.accepted + COHORT_LEN;
        let mut requests = 0;
        let result = request_at_generation(requested, expected, || {
            requests += 1;
            17
        });
        assert_eq!(result, Err((1, 2)));
        assert_eq!(requests, 0);
        assert!(clean_startup(&initial));
    }

    #[test]
    fn matching_generation_issues_exactly_one_request() {
        let mut requests = 0;
        let result = request_at_generation(2, 2, || {
            requests += 1;
            23
        });
        assert_eq!(result, Ok(23));
        assert_eq!(requests, 1);
    }

    #[test]
    fn only_exact_generation_one_world_then_generation_two_ui_is_admitted() {
        assert!(expected_world_ui_queue(&queued(), 2));
        for wrong in [
            AdmissionState {
                queue: vec![
                    QueuedUpdate {
                        generation: 1,
                        kind: UpdateKind::Ui,
                    },
                    QueuedUpdate {
                        generation: 2,
                        kind: UpdateKind::World,
                    },
                ],
                ..queued()
            },
            AdmissionState {
                queue: vec![QueuedUpdate {
                    generation: 1,
                    kind: UpdateKind::World,
                }],
                ..queued()
            },
            AdmissionState {
                accepted: 1,
                ..queued()
            },
            AdmissionState {
                ready: 1,
                ..queued()
            },
        ] {
            assert!(
                !expected_world_ui_queue(&wrong, 2),
                "wrong queue accepted: {wrong:?}"
            );
        }
    }

    #[test]
    fn partial_or_ambiguous_enqueue_never_satisfies_the_capture_admission_predicate() {
        let partial = AdmissionState {
            queue: queued().queue[..1].to_vec(),
            ..queued()
        };
        assert!(!expected_world_ui_queue(&partial, 2));
        let ambiguous = AdmissionState {
            queue: vec![
                queued().queue[0],
                queued().queue[1],
                QueuedUpdate {
                    generation: 3,
                    kind: UpdateKind::Other,
                },
            ],
            accepted: 3,
            ..queued()
        };
        assert!(!expected_world_ui_queue(&ambiguous, 2));
    }

    #[test]
    fn published_pre_take_requires_the_exact_capture_generation_and_drained_cohort() {
        let exact = CaptureWaiter {
            id: 7,
            generation: 2,
            requires_pages: false,
        };
        let state = AdmissionState {
            accepted: 2,
            ready: 2,
            published: 2,
            queue: vec![],
            captures_waiting: vec![exact],
            capture_events: 0,
        };
        assert_published_pre_take_rejections(&state, exact);
    }

    fn assert_published_pre_take_rejections(state: &AdmissionState, exact: CaptureWaiter) {
        assert!(published_before_take(state, exact, 2));
        assert!(!published_before_take(
            state,
            CaptureWaiter {
                generation: 1,
                ..exact
            },
            2,
        ));
        assert!(!published_before_take(
            state,
            CaptureWaiter {
                requires_pages: true,
                ..exact
            },
            2,
        ));
        assert!(!published_before_take(
            &AdmissionState {
                captures_waiting: vec![CaptureWaiter { id: 8, ..exact }],
                ..state.clone()
            },
            exact,
            2,
        ));
        assert!(!published_before_take(
            &AdmissionState {
                captures_waiting: vec![exact, CaptureWaiter { id: 9, ..exact }],
                ..state.clone()
            },
            exact,
            2,
        ));
        assert!(!published_before_take(
            &AdmissionState {
                published: 1,
                ..state.clone()
            },
            exact,
            2,
        ));
        assert!(!published_before_take(
            &AdmissionState {
                queue: queued().queue,
                ..state.clone()
            },
            exact,
            2,
        ));
    }
}
