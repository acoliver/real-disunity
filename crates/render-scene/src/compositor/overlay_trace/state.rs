#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    DuplicateAttempt,
    MissingPass,
    DuplicatePass,
    WrongRoot,
    WrongOutput,
    WrongTexture,
    WrongPassOps,
    MissingDraw,
    AbortedAttempt,
}

#[derive(Default)]
pub(super) enum Recording<P, D> {
    #[default]
    Idle,
    Encoding,
    Pass(P, Vec<D>),
    Complete(P, Vec<D>),
    Rejected(Failure),
}

impl<P, D> Recording<P, D> {
    pub(super) fn begin(&mut self) -> Result<(), Failure> {
        if matches!(self, Self::Idle) {
            *self = Self::Encoding;
            return Ok(());
        }
        Err(self.reject(Failure::DuplicateAttempt))
    }

    pub(super) fn pass(&mut self, pass: P) -> Result<(), Failure> {
        match self {
            Self::Encoding => {
                *self = Self::Pass(pass, Vec::new());
                Ok(())
            }
            _ => Err(self.reject(Failure::DuplicatePass)),
        }
    }

    pub(super) fn draw(&mut self, draw: D) {
        if let Self::Pass(_, draws) = self {
            draws.push(draw);
        } else {
            self.reject(Failure::MissingPass);
        }
    }

    pub(super) fn complete(&mut self) -> Result<(), Failure> {
        let failure = match std::mem::take(self) {
            Self::Pass(pass, draws) if !draws.is_empty() => {
                *self = Self::Complete(pass, draws);
                return Ok(());
            }
            Self::Pass(..) => Failure::MissingDraw,
            Self::Rejected(failure) => failure,
            _ => Failure::MissingPass,
        };
        Err(self.reject(failure))
    }

    pub(super) fn finish(self) -> Result<(P, Vec<D>), Failure> {
        match self {
            Self::Complete(pass, draws) => Ok((pass, draws)),
            Self::Rejected(failure) => Err(failure),
            Self::Idle | Self::Encoding => Err(Failure::MissingPass),
            Self::Pass(..) => Err(Failure::AbortedAttempt),
        }
    }

    pub(super) fn reject(&mut self, failure: Failure) -> Failure {
        if let Self::Rejected(first) = self {
            return *first;
        }
        *self = Self::Rejected(failure);
        failure
    }
}
