//! Why a first presented drawable was refused, and what became of an accepted request.

/// Why a queued-generation first drawable request was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FirstPresentedDrawableRequestError {
    #[error("generation {generation} has not been accepted")]
    UnknownGeneration { generation: u64 },
    #[error("generation {generation} is older than published generation {published}")]
    StaleGeneration { generation: u64, published: u64 },
    #[error("generation {generation} has already been submitted")]
    AlreadyPresented { generation: u64 },
    #[error("generation {generation} was superseded by queued generation {by}")]
    Superseded { generation: u64, by: u64 },
    #[error("a first drawable request is already outstanding")]
    AlreadyPending,
    #[error("the host is exiting")]
    Exiting,
}

/// Terminal reason when a requested generation did not produce a drawable readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPresentedDrawableFailure {
    Offscreen,
    UnsupportedTexture,
    /// The readback did not fit in device memory.
    Capacity,
    Superseded,
    Submission,
    Mapping,
    Shutdown,
}

/// Pixels from the first actual native drawable submitted for a queued scene generation.
#[derive(Clone, Debug, PartialEq)]
pub enum FirstPresentedDrawableOutcome {
    Completed {
        frame: u64,
        image: worldrunner_render_scene::offscreen::RgbaImage,
    },
    Failed(FirstPresentedDrawableFailure),
}
