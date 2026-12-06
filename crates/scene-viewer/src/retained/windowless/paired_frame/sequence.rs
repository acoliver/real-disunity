#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault<E> {
    Overflow,
    WrongStart,
    NoOrdinaryFrame,
    Closed,
    WrongEnd,
    Original(E),
}

pub(super) fn one_frame<R, T, E>(
    run: &mut R,
    expected: u64,
    cursors: impl Fn(&R) -> (u64, u64),
    frame: impl FnOnce(&mut R) -> Result<(bool, bool), E>,
    pending: impl FnOnce(&mut R) -> Result<T, E>,
) -> Result<T, Fault<E>> {
    let next = expected.checked_add(1).ok_or(Fault::Overflow)?;
    if cursors(run) != (expected, expected) {
        return Err(Fault::WrongStart);
    }
    let (submitted, closed) = frame(run).map_err(Fault::Original)?;
    if !submitted {
        return Err(Fault::NoOrdinaryFrame);
    }
    if closed {
        return Err(Fault::Closed);
    }
    if cursors(run) != (next, next) {
        return Err(Fault::WrongEnd);
    }
    pending(run).map_err(Fault::Original)
}
