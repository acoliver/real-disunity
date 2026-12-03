use std::sync::Arc;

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
    receipt: worldrunner_scene_viewer::OffscreenReceipt,
    image: Option<worldrunner_render_program::unity::offscreen::PendingImage>,
    frame: u64,
) -> crate::window_script::CaptureCheck {
    let offer = CaptureOffer::new(receipt, image);
    Box::new(move || {
        offer
            .submitted(|receipt| match receipt.outcome() {
                worldrunner_scene_viewer::OffscreenOutcome::Pending => Submission::Pending,
                worldrunner_scene_viewer::OffscreenOutcome::Replaced => Submission::Replaced,
                worldrunner_scene_viewer::OffscreenOutcome::Refused(reason) => {
                    Submission::Refused(reason)
                }
                worldrunner_scene_viewer::OffscreenOutcome::Cancelled => Submission::Cancelled,
                worldrunner_scene_viewer::OffscreenOutcome::Enqueued(ticket) => {
                    Submission::Enqueued(ticket)
                }
            })
            .map(|submitted| {
                submitted.map(|submitted| crate::retained_driver::TerminalCapture {
                    frame,
                    ticket: submitted.ticket,
                    image: submitted.image,
                })
            })
            .map_err(|error| {
                crate::PlayError::Invalid(format!(
                    "offscreen offer for capture frame {frame}: {error:?}"
                ))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::{CaptureOffer, Submission, SubmissionError};
    use std::sync::Arc;

    #[derive(Debug, PartialEq, Eq)]
    struct Receipt(u32);

    #[derive(Debug, PartialEq, Eq)]
    struct Ticket(u32);

    fn pending_error(result: Result<Option<super::SubmittedImage<Ticket, &str>>, SubmissionError>) {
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
        pending_error(result);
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
}
