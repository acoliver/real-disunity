#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Missing,
    Repeated,
    Rejected,
}

pub(super) enum Recording<T> {
    Armed,
    Recording,
    Recorded(T),
    Failed(Failure),
}

impl<T> Recording<T> {
    pub(super) fn armed() -> Self {
        Self::Armed
    }

    pub(super) fn begin(&mut self) -> Result<(), Failure> {
        match self {
            Self::Armed => {
                *self = Self::Recording;
                Ok(())
            }
            Self::Failed(error) => Err(*error),
            Self::Recording | Self::Recorded(_) => {
                *self = Self::Failed(Failure::Repeated);
                Err(Failure::Repeated)
            }
        }
    }

    pub(super) fn reject(&mut self) {
        if !matches!(self, Self::Failed(_)) {
            *self = Self::Failed(Failure::Rejected);
        }
    }

    pub(super) fn complete(&mut self, copy: T) -> Result<(), Failure> {
        match self {
            Self::Recording => {
                *self = Self::Recorded(copy);
                Ok(())
            }
            Self::Failed(error) => Err(*error),
            Self::Armed | Self::Recorded(_) => {
                self.reject();
                Err(Failure::Rejected)
            }
        }
    }

    pub(super) fn finish(self) -> Result<T, Failure> {
        match self {
            Self::Recorded(copy) => Ok(copy),
            Self::Failed(error) => Err(error),
            Self::Armed | Self::Recording => Err(Failure::Missing),
        }
    }
}
