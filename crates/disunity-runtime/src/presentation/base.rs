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
    mesh_token: u64,
}

impl Clone for PresentationBase {
    fn clone(&self) -> Self {
        Self {
            stamp: self.stamp,
            plan: Arc::clone(&self.plan),
            mesh_token: self.mesh_token,
        }
    }
}

impl PresentationBase {
    /// The authoritative plan of this observation.
    pub fn plan(&self) -> &Arc<WorldRenderPlan> {
        &self.plan
    }

    /// A base with no plan, used only to name a candidate that carries no
    /// rows. It has no token, so nothing may export against it.
    pub fn empty() -> Self {
        Self {
            stamp: ExportStamp {
                scope: ExportScope {
                    world: 0,
                    viewport: [0, 0],
                    glyph_floor: 0,
                },
                token: 0,
            },
            plan: Arc::new(WorldRenderPlan {
                camera: None,
                camera_state: None,
                clear: [0., 0., 0., 1.],
                quads: Vec::new(),
                textures: Default::default(),
            }),
            mesh_token: 0,
        }
    }

    /// Whether the caller can reuse the mesh views it accepted with `accepted`.
    /// Read the current UI and check asset generations even when the rows are shared.
    pub fn shares_mesh_views_with(&self, accepted: &PresentationBase) -> bool {
        self.mesh_token == accepted.mesh_token && self.stamp.scope == accepted.stamp.scope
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
    /// The submitted token when the native prepare retained the mesh rows.
    pub mesh_base: Option<u64>,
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
        STATUS_CHANGED => PresentationExport::Changed,
        STATUS_FULL => PresentationExport::Full,
        other => {
            return Err(HostError::Managed(format!(
                "native prepare-from-base returned unknown status {other}"
            )));
        }
    };
    reject_reused_token(
        base.map(PresentationBase::token),
        prepared.status,
        prepared.token,
    )?;
    let mesh_token = if prepared.status == STATUS_CHANGED {
        changed_mesh_token(base, scope, prepared)?
    } else {
        prepared.token
    };
    Ok(tag(PresentationBase {
        stamp,
        plan: Arc::new(read()?),
        mesh_token,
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

/// A UI rebuild advances the observation token but retains the last mesh extraction.
/// Check the submitted token again because prepare and read can be separate calls.
fn changed_mesh_token(
    base: Option<&PresentationBase>,
    scope: ExportScope,
    prepared: NativePrepared,
) -> Result<u64, HostError> {
    let base = base
        .filter(|base| base.stamp.scope == scope)
        .ok_or_else(|| {
            HostError::Managed(
                "native prepare-from-base returned Changed without a compatible retained base"
                    .into(),
            )
        })?;
    match prepared.mesh_base {
        None => Ok(prepared.token),
        Some(token) if token == base.token() => Ok(base.mesh_token),
        Some(_) => Err(HostError::Managed(
            "mesh views were prepared against a different base".into(),
        )),
    }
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
        mesh_token: base.mesh_token,
    }))
}
