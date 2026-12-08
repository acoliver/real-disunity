//! Admission of a frozen frame plan.
//!
//! A frozen plan is encoded exactly as given: nothing adds, removes or sorts its entries. The
//! stock passes still assume some orders, because the draws, uploads and attachments they were
//! written for follow them. A plan that breaks one is refused here, by name and before any
//! feature prepares, instead of producing a frame that is quietly wrong.
//!
//! These checks add to the contract checks of [`validate_plan`](super::validate_plan), which a
//! frozen plan also meets before preparation: a read of a resource nothing earlier wrote
//! ([`FrameError::MissingProducer`], unless the view declares retained contents), an entry whose
//! attachments differ from what its feature declared ([`FrameError::AttachmentContract`]) and a
//! target written twice in one pass ([`FrameError::AttachmentHazard`]).
use super::{
    FeatureDeclaration, FrameError, GamePlace, PassDeclaration, PassEntry, PassSlot, ResourceRef,
};

pub(crate) const LATE_ALPHA_REFLECTION: FrameError =
    FrameError::UnsupportedEffect("late reflection resolve with stock mesh alpha");

/// Refuses a frozen plan whose entries are listed in an order the stock passes cannot run in.
///
/// # Errors
/// [`FrameError::StockOrder`] for a role listed before a role it must follow, and
/// [`FrameError::IncompleteDepth`] for a read of the opaque depth before it is complete.
///
/// The depth prefix is the depth/normal prepass and the game's passes after it
/// ([`GamePlace::AfterDepthPrepass`]); the last of them that writes a depth completes it.
pub(crate) fn validate_stock_order(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    validate_stock_alpha(passes, features)?;
    validate_role_order(passes)?;
    validate_opaque_depth(passes, features)
}

/// Whether the stock passes of `slot` need every entry of the role `earlier` listed before them.
///
/// The reflection trace and the screen-space resolve read the reflection products Opaque writes,
/// so Opaque must have finished them. Contours attach depth read-only; resource validation alone
/// cannot establish that every Opaque entry has finished writing it.
///
/// The game's passes after the depth prepass load what the prepass wrote, and every pass that
/// reads the depth prefix (the depth pyramid, the occlusion metadata, SSAO and Opaque) must see what they added. Resource validation alone cannot establish that: those
/// passes read products the prepass already produced.
///
/// The game's passes before post are the frame's last colour writers: every other role, stock
/// or game, is listed before them. A pass there loads the scene colour, so resource validation
/// alone would accept a later writer that draws over it.
const fn must_follow(slot: PassSlot, earlier: PassSlot) -> bool {
    match slot {
        PassSlot::Game(GamePlace::BeforePost) => {
            !matches!(earlier, PassSlot::Game(GamePlace::BeforePost))
        }
        PassSlot::Game(GamePlace::AfterDepthPrepass) => {
            matches!(earlier, PassSlot::DepthNormalPrepass)
        }
        PassSlot::DepthPyramid(_)
        | PassSlot::OcclusionMetadata(_)
        | PassSlot::Ssao
        | PassSlot::SsaoBlurHorizontal
        | PassSlot::SsaoBlur
        | PassSlot::Opaque => {
            matches!(earlier, PassSlot::Game(GamePlace::AfterDepthPrepass))
        }
        PassSlot::TransparentAlpha => matches!(earlier, PassSlot::BeforeAlphaDepth),
        PassSlot::ContourIds
        | PassSlot::ReflectionTrace
        | PassSlot::ReflectionResolve
        | PassSlot::ScreenSpaceAfterTransparent => {
            matches!(earlier, PassSlot::Opaque)
        }
        _ => false,
    }
}

/// The roles of the depth prefix: the depth/normal prepass and the game's passes after it.
const fn completes_depth_prefix(slot: PassSlot) -> bool {
    matches!(
        slot,
        PassSlot::DepthNormalPrepass | PassSlot::Game(GamePlace::AfterDepthPrepass)
    )
}

/// The position of the last depth-prefix entry that writes `resource`, after which the prefix's
/// depth is complete.
fn prefix_depth_writer(passes: &[PassDeclaration], resource: ResourceRef) -> Option<usize> {
    passes
        .iter()
        .rposition(|pass| completes_depth_prefix(pass.slot) && writes_depth(pass, resource))
}

fn validate_role_order(passes: &[PassDeclaration]) -> Result<(), FrameError> {
    let caller_only = !passes
        .iter()
        .any(|pass| pass.entry() == PassEntry::STOCK_MESH_ALPHA);
    for (index, pass) in passes.iter().enumerate() {
        if let Some(needs) = passes[index + 1..].iter().find(|listed| {
            must_follow(pass.slot, listed.slot)
                || (caller_only
                    && pass.slot == PassSlot::TransparentAlpha
                    && listed.slot == PassSlot::ReflectionResolve)
        }) {
            return Err(FrameError::StockOrder {
                pass: pass.entry(),
                needs: needs.entry(),
            });
        }
    }
    Ok(())
}

fn validate_stock_alpha(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    let Some(alpha) = passes
        .iter()
        .position(|pass| pass.entry() == PassEntry::STOCK_MESH_ALPHA)
    else {
        return Ok(());
    };
    let scene_color = passes[alpha].color.as_ref().map(|color| color.resource);
    let stock_resolve = PassEntry::new(PassSlot::ReflectionResolve);
    let pre_alpha_reflections = passes.iter().any(|pass| pass.entry() == stock_resolve);
    let alpha_position = PassSlot::TransparentAlpha.forward_order(pre_alpha_reflections);
    let required = if pre_alpha_reflections
        && passes[alpha + 1..]
            .iter()
            .any(|pass| reflection_producer(pass.slot))
    {
        unresolved_reflection_reads(&passes[..alpha], features)
    } else {
        std::collections::BTreeSet::new()
    };
    for (index, pass) in passes.iter().enumerate() {
        let needs = if pass.slot == PassSlot::BeforeAlphaDepth {
            passes[index + 1..].iter().find(|candidate| {
                precedes_alpha_snapshot(candidate, pass.entry(), features, pre_alpha_reflections)
            })
        } else if index == alpha {
            passes[alpha + 1..].iter().find(|candidate| {
                if candidate.slot == PassSlot::ReflectionResolve {
                    candidate.entry() == stock_resolve
                } else if reflection_producer(candidate.slot) {
                    candidate
                        .written()
                        .iter()
                        .any(|(resource, _)| required.contains(resource))
                } else {
                    candidate.slot == PassSlot::TransparentAlpha
                        || candidate.slot.forward_order(pre_alpha_reflections) < alpha_position
                }
            })
        } else if index < alpha && pass.slot == PassSlot::AfterWaterDepth {
            Some(&passes[alpha])
        } else if index > alpha && is_late_reflection_resolve(pass, scene_color, features) {
            return Err(LATE_ALPHA_REFLECTION);
        } else {
            None
        };
        if let Some(needs) = needs {
            return Err(FrameError::StockOrder {
                pass: pass.entry(),
                needs: needs.entry(),
            });
        }
    }
    Ok(())
}

const fn reflection_producer(slot: PassSlot) -> bool {
    matches!(
        slot,
        PassSlot::ReflectionDepthPyramid(_)
            | PassSlot::ReflectionTrace
            | PassSlot::ReflectionMip(_)
    )
}

/// Walk backwards from the resolve so an already satisfied read doesn't constrain a later writer.
fn unresolved_reflection_reads(
    prefix: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> std::collections::BTreeSet<ResourceRef> {
    let mut required = std::collections::BTreeSet::new();
    for pass in prefix.iter().rev() {
        let mut contributes = false;
        for (resource, _) in pass.written() {
            contributes |= required.remove(&resource);
        }
        if pass.entry() == PassEntry::new(PassSlot::ReflectionResolve)
            || (contributes && reflection_producer(pass.slot))
        {
            required.extend(
                features
                    .iter()
                    .flat_map(|feature| &feature.passes)
                    .filter(|feature| feature.entry() == pass.entry())
                    .flat_map(|feature| feature.reads.iter().copied()),
            );
        }
    }
    required
}

fn precedes_alpha_snapshot(
    candidate: &PassDeclaration,
    snapshot: PassEntry,
    features: &[FeatureDeclaration],
    pre_alpha_reflections: bool,
) -> bool {
    matches!(
        candidate.slot,
        PassSlot::Opaque | PassSlot::TransparentWater | PassSlot::TransparentWaterMask
    ) || (candidate.slot.forward_order(pre_alpha_reflections)
        < PassSlot::BeforeAlphaDepth.forward_order(pre_alpha_reflections)
        && candidate
            .depth
            .as_ref()
            .is_some_and(|depth| !depth.read_only && reads(snapshot, features, depth.resource)))
}

fn is_late_reflection_resolve(
    pass: &PassDeclaration,
    scene_color: Option<ResourceRef>,
    features: &[FeatureDeclaration],
) -> bool {
    scene_color.is_some_and(|scene_color| {
        pass.written()
            .iter()
            .any(|(resource, _)| *resource == scene_color)
    }) && features
        .iter()
        .flat_map(|feature| &feature.passes)
        .any(|feature| {
            feature.entry() == pass.entry()
                && feature
                    .reads
                    .iter()
                    .any(|read| read.name == crate::REFLECTION_RADIANCE)
        })
}

fn writes_depth(pass: &PassDeclaration, resource: ResourceRef) -> bool {
    pass.depth
        .as_ref()
        .is_some_and(|depth| depth.resource == resource && !depth.read_only)
}

/// A pass that reads the depth Opaque draws with reads it complete: after the last depth-prefix
/// entry that writes it, or after every Opaque entry that writes it. A pass reads it by listing it among its feature's
/// reads or by testing against it through a read-only depth attachment; a pass that attaches it
/// for writing is a writer and is not held to this.
fn validate_opaque_depth(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    let mut resources: Vec<ResourceRef> = Vec::new();
    for opaque in passes.iter().filter(|pass| pass.slot == PassSlot::Opaque) {
        let depth = opaque.depth.as_ref().filter(|depth| !depth.read_only);
        if let Some(depth) = depth
            && !resources.contains(&depth.resource)
        {
            resources.push(depth.resource);
        }
    }
    for resource in resources {
        let prepass = prefix_depth_writer(passes, resource);
        let opaque = passes
            .iter()
            .rposition(|pass| pass.slot == PassSlot::Opaque && writes_depth(pass, resource));
        for (index, pass) in passes.iter().enumerate() {
            let complete = prepass.is_some_and(|prepass| prepass < index)
                || opaque.is_some_and(|opaque| opaque < index);
            if complete {
                continue;
            }
            let reader = tests_depth(pass, resource)
                || (!attaches(pass, resource) && reads(pass.entry(), features, resource));
            if reader {
                return Err(FrameError::IncompleteDepth {
                    pass: pass.entry(),
                    resource,
                });
            }
        }
    }
    Ok(())
}

/// Whether the pass tests against `resource` through a read-only depth attachment.
fn tests_depth(pass: &PassDeclaration, resource: ResourceRef) -> bool {
    pass.depth
        .as_ref()
        .is_some_and(|depth| depth.resource == resource && depth.read_only)
}

fn attaches(pass: &PassDeclaration, resource: ResourceRef) -> bool {
    pass.color
        .iter()
        .chain(&pass.additional_colors)
        .chain(&pass.depth)
        .any(|attachment| attachment.resource == resource)
}

fn reads(entry: PassEntry, features: &[FeatureDeclaration], resource: ResourceRef) -> bool {
    features
        .iter()
        .flat_map(|feature| &feature.passes)
        .any(|pass| pass.entry() == entry && pass.reads.contains(&resource))
}
