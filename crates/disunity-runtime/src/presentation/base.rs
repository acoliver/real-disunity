//! Resolves native prepare replies against the caller's last accepted observation.
use std::sync::Arc;

use worldrunner_world_simulation::presentation::extraction::WorldRenderPlan;

use crate::HostError;

pub(super) const BASE_REVISION: u32 = 1;
const STATUS_FULL: u32 = 0;
const STATUS_SAME: u32 = 1;
const STATUS_CHANGED: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExportScope {
    pub world: u64,
    pub viewport: [u32; 2],
    pub glyph_floor: u64,
}

/// The caller's retained prepared frame. Keep it as the base after the viewer accepts it.
#[derive(Debug)]
pub struct PresentationBase {
    stamp: ExportStamp,
    plan: Arc<WorldRenderPlan>,
}

impl PresentationBase {
    /// The authoritative plan of this observation.
    pub fn plan(&self) -> &Arc<WorldRenderPlan> {
        &self.plan
    }

    pub(super) fn token(&self) -> u64 {
        self.stamp.token
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ExportStamp {
    scope: ExportScope,
    token: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NativePrepared {
    pub status: u32,
    pub token: u64,
}

/// A frame the native image has prepared and the caller has not yet copied out: where it was
/// asked for and the header and reply of the prepare. Pass it to
/// [`DisunityHost::read_prepared_presentation`](crate::DisunityHost::read_prepared_presentation)
/// with the same base the prepare was asked against.
#[derive(Clone, Copy, Debug)]
pub struct PreparedPresentation {
    pub(super) scope: ExportScope,
    pub(super) native: NativePrepared,
    pub(super) header: crate::native::DisunityPresentation,
}

/// The disposition and base for one prepared export.
#[derive(Debug)]
pub enum PresentationExport {
    /// The native observation is unchanged and the plan allocation is shared.
    Same(PresentationBase),
    /// A compatible base has intervening changes and the returned plan is complete.
    Changed(PresentationBase),
    /// There is no verified base and the returned plan is complete.
    Full(PresentationBase),
}

/// Resolves one native prepare-from-base reply against the caller's retained base.
///
/// Per the revision-1 contract, Full and Changed must carry a new nonzero token that
/// differs from the token the caller submitted, Changed additionally requires a
/// compatible retained base at the exact requested scope, and Same requires an exact
/// scope-and-token match. The `read` closure copies the authoritative rows exactly once
/// and runs only for Full and Changed.
pub(super) fn finish_export(
    scope: ExportScope,
    prepared: NativePrepared,
    base: Option<&PresentationBase>,
    read: impl FnOnce() -> Result<WorldRenderPlan, HostError>,
) -> Result<PresentationExport, HostError> {
    if prepared.token == 0 {
        return Err(HostError::Managed(
            "native prepare-from-base returned a zero token".into(),
        ));
    }
    let stamp = ExportStamp {
        scope,
        token: prepared.token,
    };
    if prepared.status == STATUS_SAME {
        return reuse_base(base, stamp);
    }
    let tag = match prepared.status {
        STATUS_CHANGED => {
            reject_reused_token(
                base.map(PresentationBase::token),
                prepared.status,
                prepared.token,
            )?;
            require_compatible_base(base, scope)?;
            PresentationExport::Changed
        }
        STATUS_FULL => {
            reject_reused_token(
                base.map(PresentationBase::token),
                prepared.status,
                prepared.token,
            )?;
            PresentationExport::Full
        }
        other => {
            return Err(HostError::Managed(format!(
                "native prepare-from-base returned unknown status {other}"
            )));
        }
    };
    Ok(tag(PresentationBase {
        stamp,
        plan: Arc::new(read()?),
    }))
}

/// Full and Changed rebuild the frame, so their token must be new: returning the token
/// the caller just submitted means the native side did not prepare a fresh frame.
fn reject_reused_token(submitted: Option<u64>, status: u32, token: u64) -> Result<(), HostError> {
    if submitted == Some(token) {
        return Err(HostError::Managed(format!(
            "native prepare-from-base returned status {status} reusing the submitted token {token}"
        )));
    }
    Ok(())
}

/// A Changed reply only has meaning against a retained observation at the exact requested
/// scope that carries the token the caller submitted.
fn require_compatible_base(
    base: Option<&PresentationBase>,
    scope: ExportScope,
) -> Result<(), HostError> {
    if !base.is_some_and(|base| base.stamp.scope == scope) {
        return Err(HostError::Managed(
            "native prepare-from-base returned Changed without a compatible retained base".into(),
        ));
    }
    Ok(())
}

fn reuse_base(
    base: Option<&PresentationBase>,
    stamp: ExportStamp,
) -> Result<PresentationExport, HostError> {
    let base = base.filter(|base| base.stamp == stamp).ok_or_else(|| {
        HostError::Managed("native prepare-from-base returned a contradictory Same".into())
    })?;
    Ok(PresentationExport::Same(PresentationBase {
        stamp,
        plan: Arc::clone(&base.plan),
    }))
}
