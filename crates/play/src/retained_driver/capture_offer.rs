use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::PendingImage;
use worldrunner_scene_viewer::{OffscreenOutcome, OffscreenReceipt};

use crate::{
    PlayError, TerminalCapture,
    window_script::{CaptureCheck, CheckedCapture},
};

#[cfg(feature = "test-support")]
use crate::{AuthoredProducerOutcome, offscreen::AdaptProducerError};
#[cfg(feature = "test-support")]
use worldrunner_render_program::unity::offscreen::producer::ProducerObservation;

#[cfg(feature = "test-support")]
pub(super) type PendingProducer = Result<ProducerObservation, AdaptProducerError>;

pub(super) struct CaptureOffer<R, I> {
    receipt: R,
    image: Option<I>,
}

impl<R, I> CaptureOffer<R, I> {
    pub(super) fn new(receipt: R, image: Option<I>) -> Self {
        Self { receipt, image }
    }

    pub(super) fn submitted<T>(
        self,
        observe: impl FnOnce(R) -> Submission<T>,
    ) -> Result<Option<SubmittedImage<T, I>>, SubmissionError> {
        match observe(self.receipt) {
            Submission::Enqueued(ticket) => {
                Ok(self.image.map(|image| SubmittedImage { ticket, image }))
            }
            Submission::Pending => Err(SubmissionError::Pending),
            Submission::Replaced => Err(SubmissionError::Replaced),
            Submission::Refused(reason) => Err(SubmissionError::Refused(reason)),
            Submission::Cancelled => Err(SubmissionError::Cancelled),
        }
    }

    fn checked<T, C>(
        self,
        frame: u64,
        observe: impl FnOnce(R) -> Submission<T>,
        release: impl FnOnce(SubmittedImage<T, I>) -> C,
    ) -> Result<Option<C>, PlayError> {
        let submitted = self.submitted(observe).map_err(|error| {
            PlayError::Invalid(format!(
                "offscreen offer for capture frame {frame}: {error:?}"
            ))
        })?;
        Ok(submitted.map(release))
    }
}

pub(super) enum Submission<T> {
    Pending,
    Replaced,
    Refused(Arc<str>),
    Cancelled,
    Enqueued(T),
}

pub(super) struct SubmittedImage<T, I> {
    pub(super) ticket: T,
    pub(super) image: I,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SubmissionError {
    Pending,
    Replaced,
    Refused(Arc<str>),
    Cancelled,
}

pub(super) fn check(
    receipt: OffscreenReceipt,
    image: Option<PendingImage>,
    frame: u64,
    #[cfg(feature = "test-support")] producer: Option<PendingProducer>,
) -> CaptureCheck {
    let offer = CaptureOffer::new(receipt, image);
    CaptureCheck::new(move || {
        offer.checked(
            frame,
            |receipt| match receipt.outcome() {
                OffscreenOutcome::Pending => Submission::Pending,
                OffscreenOutcome::Replaced => Submission::Replaced,
                OffscreenOutcome::Refused(reason) => Submission::Refused(reason),
                OffscreenOutcome::Cancelled => Submission::Cancelled,
                OffscreenOutcome::Enqueued(ticket) => Submission::Enqueued(ticket),
            },
            |submitted| CheckedCapture {
                terminal: TerminalCapture {
                    frame,
                    ticket: submitted.ticket,
                    image: submitted.image,
                },
                #[cfg(feature = "test-support")]
                producer: producer
                    .as_ref()
                    .map(|producer| producer_outcome(release_producer(producer))),
            },
        )
    })
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy)]
enum ProducerResult {
    AdaptRefused(AdaptProducerError),
    Observation(
        Option<
            Result<
                worldrunner_render_program::unity::offscreen::producer::CheckedProducer,
                worldrunner_render_program::unity::offscreen::producer::ProducerRefusal,
            >,
        >,
    ),
}

#[cfg(feature = "test-support")]
fn producer_outcome(result: ProducerResult) -> AuthoredProducerOutcome {
    match result {
        ProducerResult::AdaptRefused(refusal) => AuthoredProducerOutcome::AdaptRefused(refusal),
        ProducerResult::Observation(None) => AuthoredProducerOutcome::UnsettledObservation,
        ProducerResult::Observation(Some(Ok(checked))) => AuthoredProducerOutcome::Checked(checked),
        ProducerResult::Observation(Some(Err(refusal))) => {
            AuthoredProducerOutcome::ProducerRefused(refusal)
        }
    }
}

#[cfg(feature = "test-support")]
fn release_producer(producer: &PendingProducer) -> ProducerResult {
    match producer {
        Err(refusal) => ProducerResult::AdaptRefused(*refusal),
        Ok(observation) => ProducerResult::Observation(observation.result()),
    }
}

#[cfg(feature = "test-support")]
pub(super) fn finalize_selected_capture<C, T>(
    captures: Vec<C>,
    original: Result<Option<(T, Option<AuthoredProducerOutcome>)>, PlayError>,
    frame: u64,
) -> Result<(Vec<C>, T, AuthoredProducerOutcome), PlayError> {
    let (capture, producer) = original?.ok_or_else(|| super::missing_terminal(frame))?;
    let producer = producer.unwrap_or(AuthoredProducerOutcome::MissingObservation);
    Ok((captures, capture, producer))
}

#[cfg(test)]
mod tests {
    use super::{CaptureOffer, Submission, SubmissionError};
    use std::sync::Arc;

    #[derive(Debug, PartialEq, Eq)]
    struct Receipt(u32);

    #[derive(Debug, PartialEq, Eq)]
    struct Ticket(u32);

    fn pending_error(
        result: &Result<Option<super::SubmittedImage<Ticket, &str>>, SubmissionError>,
    ) {
        assert!(matches!(result, Err(SubmissionError::Pending)));
    }

    fn unrelated_receipt_enqueue() -> Submission<Ticket> {
        let receipt = Receipt(8);
        Submission::Enqueued(Ticket(receipt.0))
    }

    #[test]
    fn enqueued_original_receipt_returns_its_image_and_exact_ticket() {
        let offer = CaptureOffer::new(Receipt(7), Some("original image"));
        let result = offer.submitted(|receipt| {
            assert_eq!(receipt, Receipt(7));
            Submission::Enqueued(Ticket(41))
        });
        let submitted = result.expect("the original receipt was enqueued").unwrap();
        assert_eq!(submitted.ticket, Ticket(41));
        assert_eq!(submitted.image, "original image");
    }

    #[test]
    fn pending_with_unrelated_enqueue_does_not_handoff_image() {
        assert!(matches!(
            unrelated_receipt_enqueue(),
            Submission::Enqueued(Ticket(8))
        ));
        let offer = CaptureOffer::new(Receipt(7), Some("original image"));
        let result = offer.submitted(|receipt| {
            assert_eq!(receipt, Receipt(7));
            Submission::Pending
        });
        pending_error(&result);
    }

    #[test]
    fn replaced_submission_is_a_distinct_error_without_image_handoff() {
        assert!(matches!(
            unrelated_receipt_enqueue(),
            Submission::Enqueued(Ticket(8))
        ));
        let offer = CaptureOffer::new(Receipt(7), Some("original image"));
        let result = offer.submitted(|_| Submission::<Ticket>::Replaced);
        assert!(matches!(result, Err(SubmissionError::Replaced)));
    }

    #[test]
    fn refused_submission_preserves_reason_without_image_handoff() {
        assert!(matches!(
            unrelated_receipt_enqueue(),
            Submission::Enqueued(Ticket(8))
        ));
        let reason: Arc<str> = Arc::from("capture pool is full");
        let offer = CaptureOffer::new(Receipt(7), Some("original image"));
        let result = offer.submitted(|_| Submission::<Ticket>::Refused(Arc::clone(&reason)));
        assert!(matches!(
            result,
            Err(SubmissionError::Refused(actual)) if actual == reason
        ));
    }

    #[test]
    fn cancelled_submission_is_a_distinct_error_without_image_handoff() {
        assert!(matches!(
            unrelated_receipt_enqueue(),
            Submission::Enqueued(Ticket(8))
        ));
        let offer = CaptureOffer::new(Receipt(7), Some("original image"));
        let result = offer.submitted(|_| Submission::<Ticket>::Cancelled);
        assert!(matches!(result, Err(SubmissionError::Cancelled)));
    }

    #[test]
    fn enqueued_without_staged_image_succeeds_without_submitted_image() {
        let offer = CaptureOffer::<_, &str>::new(Receipt(7), None);
        let result = offer.submitted(|receipt| {
            assert_eq!(receipt, Receipt(7));
            Submission::Enqueued(Ticket(41))
        });
        assert!(result.expect("the receipt was enqueued").is_none());
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn producer_release_requires_the_original_enqueue_and_image() {
        use worldrunner_render_program::unity::offscreen::producer::ProducerObservation;

        let refusal: Arc<str> = Arc::from("original packet refused");
        let refused = CaptureOffer::new(Receipt(7), Some("original image")).checked(
            0,
            |_| Submission::<Ticket>::Refused(refusal),
            |submitted| {
                let outcome = super::producer_outcome(super::release_producer(&Ok(
                    ProducerObservation::default(),
                )));
                (submitted.ticket, submitted.image, outcome)
            },
        );
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("original packet refused")
        );

        let imageless = CaptureOffer::<_, &str>::new(Receipt(7), None).checked(
            0,
            |_| Submission::Enqueued(Ticket(41)),
            |submitted| {
                let outcome = super::producer_outcome(super::release_producer(&Ok(
                    ProducerObservation::default(),
                )));
                (submitted.ticket, submitted.image, outcome)
            },
        );
        assert!(imageless.unwrap().is_none());

        let unsettled = CaptureOffer::new(Receipt(7), Some("original image")).checked(
            0,
            |_| Submission::Enqueued(Ticket(41)),
            |submitted| {
                let outcome = super::producer_outcome(super::release_producer(&Ok(
                    ProducerObservation::default(),
                )));
                (submitted.ticket, submitted.image, outcome)
            },
        );
        let (ticket, image, outcome) = unsettled.unwrap().expect("original enqueue has its image");
        assert_eq!(ticket, Ticket(41));
        assert_eq!(image, "original image");
        assert!(matches!(
            outcome,
            crate::AuthoredProducerOutcome::UnsettledObservation
        ));
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn enqueued_original_image_releases_the_typed_adaptation_refusal() {
        use crate::{AuthoredProducerOutcome, offscreen::AdaptProducerError};

        let released = CaptureOffer::new(Receipt(7), Some("original image"))
            .checked(
                0,
                |_| Submission::Enqueued(Ticket(41)),
                |submitted| {
                    let outcome = super::producer_outcome(super::release_producer(&Err(
                        AdaptProducerError::WorkMismatch,
                    )));
                    (submitted.ticket, submitted.image, outcome)
                },
            )
            .unwrap();
        assert!(matches!(
            released,
            Some((
                Ticket(41),
                "original image",
                AuthoredProducerOutcome::AdaptRefused(AdaptProducerError::WorkMismatch)
            ))
        ));
    }
}

#[cfg(all(test, feature = "test-support"))]
mod selected_candidate_caller_tests {
    use super::{CaptureOffer, ProducerResult, Submission};
    use crate::{AuthoredProducerOutcome, offscreen::AdaptProducerError};
    use worldrunner_render_program::unity::offscreen::producer::{
        AuthoredProducer, Backing, CheckedCopyFact, ColorCell, ColorOutput, ColorSlotFact,
        LaterOperationFact, NativeIdentity, NativeWriteFact, OperationFact, OperationWork,
        RasterId, StageId, TextureRange, resolve_selected_candidate,
    };

    const BACKING: Backing = Backing {
        allocation_id: 19,
        generation: 5,
    };

    fn id(name: &'static str, occurrence: u32) -> RasterId {
        RasterId::new(StageId::new(name, 0), occurrence)
    }

    fn selected() -> AuthoredProducer {
        AuthoredProducer {
            work_ordinal: 103,
            record_index: 14,
            output: ColorOutput {
                slot: 1,
                texture: worldrunner_render_program::ids::TextureId(91),
                mip: 3,
            },
        }
    }

    fn cell() -> ColorCell {
        ColorCell {
            texture: selected().output.texture,
            backing: BACKING,
            mip: 3,
            layer: 0,
            aspect: wgpu::TextureAspect::All,
            version: 1,
        }
    }

    fn operations() -> Vec<OperationFact> {
        vec![OperationFact {
            id: id("authored indexed writer", 26),
            source_record: Some(14),
            work: OperationWork::Draws {
                draw_count: 1,
                colors: vec![
                    None,
                    Some(ColorSlotFact {
                        cell: cell(),
                        store: wgpu::StoreOp::Store,
                        clears: false,
                        draw_writes: true,
                        resolve: None,
                    }),
                ],
            },
        }]
    }

    fn full_extent() -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: 16,
            height: 8,
            depth_or_array_layers: 1,
        }
    }

    fn selected_candidate()
    -> worldrunner_render_program::unity::offscreen::producer::CheckedProducer {
        let admitted_indices = [0, 1, 2, 3, 4, 6, 8, 9];
        resolve_selected_candidate(
            &selected(),
            BACKING,
            NativeIdentity(0x991),
            &operations(),
            5,
            &admitted_indices,
        )
        .unwrap()
        .finish(
            1,
            |original, admitted_index| {
                if original == 7 {
                    assert_eq!(admitted_index, 9);
                    return Ok(LaterOperationFact {
                        id: id("later overwrite", 28),
                        native_writes: vec![NativeWriteFact {
                            native_identity: NativeIdentity(0x991),
                            backing: BACKING,
                            range: TextureRange::single(3, 0, wgpu::TextureAspect::All),
                            access: worldrunner_render_program::unity::offscreen::producer::AccessMode::Write,
                        }],
                        copy_source: None,
                    });
                }
                assert_eq!((original, admitted_index), (6, 8));
                Ok(LaterOperationFact {
                    id: id("selected source copy", 27),
                    native_writes: Vec::<NativeWriteFact>::new(),
                    copy_source: Some(CheckedCopyFact {
                        native_identity: NativeIdentity(0x991),
                        backing: BACKING,
                        range: TextureRange {
                            mips: 3..4,
                            layers: 0..1,
                            aspect: wgpu::TextureAspect::All,
                        },
                        version: 1,
                        sample_count: 1,
                        origin: wgpu::Origin3d::ZERO,
                        extent: full_extent(),
                        whole_extent: full_extent(),
                    }),
                })
            },
            &admitted_indices,
        )
        .unwrap()
    }

    #[test]
    fn successful_play_finalization_releases_the_original_capture_and_checked_candidate() {
        let checked = selected_candidate();
        assert_eq!(checked.authored_ordinal, 103);
        assert_eq!(checked.record_index, 14);
        assert_eq!(checked.producer.operation_index, 5);
        assert_eq!(checked.producer.id, id("authored indexed writer", 26));
        assert_eq!(checked.producer.cell, cell());
        assert_eq!(checked.admitted_index, 6);
        assert_eq!(
            checked.first_event.unwrap().id,
            id("selected source copy", 27)
        );
        assert_eq!(checked.first_event.unwrap().operation_index, 6);
        assert_eq!(checked.first_event.unwrap().admitted_index, 8);

        let offer = CaptureOffer::new(7, Some("original terminal image"));
        let original = offer.checked(
            29,
            |receipt| {
                assert_eq!(receipt, 7);
                Submission::Enqueued(73)
            },
            |submitted| {
                (
                    submitted,
                    Some(super::producer_outcome(ProducerResult::Observation(Some(
                        Ok(checked),
                    )))),
                )
            },
        );
        let finalized = super::finalize_selected_capture(vec!["earlier capture"], original, 29)
            .expect("checked producer released with its enqueued original image");
        assert_eq!(finalized.0, vec!["earlier capture"]);
        assert_eq!(finalized.1.ticket, 73);
        assert_eq!(finalized.1.image, "original terminal image");
        assert!(
            matches!(finalized.2, AuthoredProducerOutcome::Checked(value)
            if value == checked && value.first_event.unwrap().kind
                == worldrunner_render_program::unity::offscreen::producer::FirstEventKind::CopySource)
        );
    }

    #[test]
    fn observation_projection_preserves_typed_adaptation_refusal() {
        let outcome = super::producer_outcome(ProducerResult::AdaptRefused(
            AdaptProducerError::WorkMismatch,
        ));
        assert!(matches!(
            outcome,
            AuthoredProducerOutcome::AdaptRefused(AdaptProducerError::WorkMismatch)
        ));
    }
}

#[cfg(all(test, feature = "test-support"))]
mod selected_capture_finalizer_precedence_tests {
    use super::ProducerResult;
    use super::{CaptureOffer, Submission, SubmittedImage};
    use crate::{AuthoredProducerOutcome, PlayError};

    #[derive(Debug, PartialEq, Eq)]
    struct Receipt(u32);

    #[derive(Debug, PartialEq, Eq)]
    struct Ticket(u64);

    type Captured = SubmittedImage<Ticket, &'static str>;
    struct OriginalOffer(Result<Option<(Captured, Option<AuthoredProducerOutcome>)>, PlayError>);
    type Finalized = (Vec<&'static str>, Captured, AuthoredProducerOutcome);

    fn finalize(
        captures: Vec<&'static str>,
        original: OriginalOffer,
    ) -> Result<Finalized, PlayError> {
        super::finalize_selected_capture(captures, original.0, 29)
    }

    #[test]
    fn missing_and_unsettled_diagnostics_stay_typed_beside_the_enqueued_image() {
        let offer = CaptureOffer::new(Receipt(7), Some("selected original image"));
        let original = offer
            .checked(
                29,
                |receipt| {
                    assert_eq!(receipt, Receipt(7));
                    Submission::Enqueued(Ticket(73))
                },
                |submitted| (submitted, None),
            )
            .unwrap();
        let (captures, submitted, outcome) =
            finalize(vec!["earlier"], OriginalOffer(Ok(original))).unwrap();
        assert_eq!(captures, vec!["earlier"]);
        assert_eq!(submitted.ticket, Ticket(73));
        assert_eq!(submitted.image, "selected original image");
        assert!(matches!(
            outcome,
            AuthoredProducerOutcome::MissingObservation
        ));

        let unsettled = super::producer_outcome(ProducerResult::Observation(None));
        let offer = CaptureOffer::new(Receipt(8), Some("same original image"));
        let original = offer
            .checked(
                29,
                |receipt| {
                    assert_eq!(receipt, Receipt(8));
                    Submission::Enqueued(Ticket(74))
                },
                |submitted| (submitted, Some(unsettled)),
            )
            .unwrap();
        let (captures, submitted, outcome) =
            finalize(vec!["earlier"], OriginalOffer(Ok(original))).unwrap();
        assert_eq!(captures, vec!["earlier"]);
        assert_eq!(submitted.ticket, Ticket(74));
        assert_eq!(submitted.image, "same original image");
        assert!(matches!(
            outcome,
            AuthoredProducerOutcome::UnsettledObservation
        ));
    }

    #[test]
    fn original_receipt_and_missing_image_errors_precede_diagnostic_finalization() {
        let offer = CaptureOffer::new(Receipt(7), Some("must not hand off"));
        let receipt_error = offer.checked(
            29,
            |receipt| {
                assert_eq!(receipt, Receipt(7));
                Submission::<Ticket>::Refused("original receipt refused".into())
            },
            |submitted| (submitted, None),
        );
        let error = finalize(vec!["earlier"], OriginalOffer(receipt_error))
            .err()
            .expect("ordinary capture error");
        assert!(error.to_string().contains("original receipt refused"));

        let offer = CaptureOffer::<_, &'static str>::new(Receipt(9), None);
        let no_image = offer
            .checked(
                29,
                |receipt| {
                    assert_eq!(receipt, Receipt(9));
                    Submission::Enqueued(Ticket(75))
                },
                |submitted| (submitted, None),
            )
            .unwrap();
        let error = finalize(vec!["earlier"], OriginalOffer(Ok(no_image)))
            .err()
            .expect("ordinary capture error");
        assert_eq!(
            error.to_string(),
            super::super::missing_terminal(29).to_string()
        );
    }
}
