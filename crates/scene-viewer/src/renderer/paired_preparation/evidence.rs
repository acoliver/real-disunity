pub struct Evidence<P, T> {
    pub pre: P,
    pub terminal: T,
}

impl<P, T> Evidence<P, T> {
    pub fn join<B: Eq>(
        pre: P,
        terminal: T,
        pre_buffer: impl FnOnce(&P) -> &B,
        terminal_buffer: impl FnOnce(&T) -> &B,
    ) -> Option<Self> {
        (pre_buffer(&pre) != terminal_buffer(&terminal)).then_some(Self { pre, terminal })
    }
}

pub(super) enum CompletionError<E> {
    Preparation(E),
    MissingEvidence,
}

fn complete<T, P, E>(
    prepared: Result<T, E>,
    provisional: Option<P>,
) -> Result<(T, P), CompletionError<E>> {
    let prepared = prepared.map_err(CompletionError::Preparation)?;
    let provisional = provisional.ok_or(CompletionError::MissingEvidence)?;
    Ok((prepared, provisional))
}

pub fn finish<T, P, E>(
    prepared: Result<T, E>,
    provisional: Option<P>,
    evidence: &mut Option<P>,
    missing: E,
) -> Result<T, E> {
    match complete(prepared, provisional) {
        Ok((prepared, recorded)) => {
            *evidence = Some(recorded);
            Ok(prepared)
        }
        Err(CompletionError::Preparation(error)) => Err(error),
        Err(CompletionError::MissingEvidence) => Err(missing),
    }
}

#[cfg(test)]
fn publish(
    prepared: Result<u32, &'static str>,
    pre: Option<u32>,
    terminal: Option<u32>,
    published: &mut Option<(u32, Option<u32>)>,
) -> Result<u32, &'static str> {
    let provisional = pre
        .zip(terminal)
        .and_then(|(pre, terminal)| Evidence::join(pre, terminal, |pre| pre, |term| term));
    let mut evidence = None;
    let result = finish(prepared, provisional, &mut evidence, "missing pair");
    *published = evidence.map(|pair| (pair.pre, Some(pair.terminal)));
    result
}

#[cfg(test)]
#[path = "publication_tests.rs"]
mod publication_tests;

#[cfg(test)]
mod tests {
    use super::finish;

    #[test]
    fn original_prepare_error_precedes_missing_provisional_evidence() {
        let mut evidence = None;
        assert_eq!(
            finish::<(), (), _>(
                Err("original prepare failure"),
                None,
                &mut evidence,
                "missing",
            ),
            Err("original prepare failure")
        );
        assert!(evidence.is_none());
    }

    #[test]
    fn checked_prepare_failure_discards_provisional_evidence() {
        let mut evidence = None;
        assert_eq!(
            finish::<(), String, &str>(
                Err("native finish failure"),
                Some(String::from("provisional copy")),
                &mut evidence,
                "missing",
            ),
            Err("native finish failure")
        );
        assert!(evidence.is_none());
    }

    #[test]
    fn checked_prepare_requires_provisional_evidence() {
        let mut evidence = None;
        assert_eq!(
            finish::<i32, (), _>(Ok(17), None, &mut evidence, "missing"),
            Err("missing")
        );
        assert!(evidence.is_none());
    }

    #[test]
    fn checked_prepare_returns_the_original_frame_and_provisional_evidence_once() {
        let mut evidence = None;
        let frame = finish(
            Ok::<i32, ()>(17),
            Some(String::from("recorded copy")),
            &mut evidence,
            (),
        );
        assert_eq!(frame, Ok(17));
        assert_eq!(evidence.as_deref(), Some("recorded copy"));
    }
}
