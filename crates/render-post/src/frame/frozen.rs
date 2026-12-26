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
/// [`FrameError::UnsupportedEffect`] for a reflection composite into the stock alpha target
/// after stock mesh alpha, [`FrameError::StockOrder`] for a role listed before a role it must follow, and
/// [`FrameError::IncompleteDepth`] for a read of the opaque depth before it is complete.
///
/// The depth prefix is the depth/normal prepass, the shared deferred G-buffer when present,
/// and the game's passes at [`GamePlace::AfterDepthPrepass`] and
/// [`GamePlace::AfterDeferredGbuffer`]; the last depth writer completes it.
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
        PassSlot::Game(GamePlace::AfterDeferredGbuffer) => matches!(
            earlier,
            PassSlot::DepthNormalPrepass
                | PassSlot::Game(GamePlace::AfterDepthPrepass)
                | PassSlot::DeferredGbuffer
        ),
        PassSlot::DeferredGbuffer => matches!(
            earlier,
            PassSlot::DepthNormalPrepass | PassSlot::Game(GamePlace::AfterDepthPrepass)
        ),
        PassSlot::DepthPyramid(_)
        | PassSlot::OcclusionMetadata(_)
        | PassSlot::Ssao
        | PassSlot::SsaoBlurHorizontal
        | PassSlot::SsaoBlur => matches!(
            earlier,
            PassSlot::Game(GamePlace::AfterDepthPrepass | GamePlace::AfterDeferredGbuffer)
                | PassSlot::DeferredGbuffer
        ),
        PassSlot::DeferredLighting => matches!(earlier, PassSlot::DeferredGbuffer),
        // Opaque loads the colour the deferred lighting wrote; validation of reads alone would
        // accept the lighting drawing over it afterwards.
        PassSlot::Opaque => matches!(
            earlier,
            PassSlot::Game(GamePlace::AfterDepthPrepass | GamePlace::AfterDeferredGbuffer)
                | PassSlot::DeferredGbuffer
                | PassSlot::DeferredLighting
        ),
        PassSlot::ContourIds
        | PassSlot::ReflectionTrace
        | PassSlot::ScreenSpaceAfterTransparent => {
            matches!(earlier, PassSlot::Opaque)
        }
        _ => false,
    }
}

/// The roles of the depth prefix: the depth/normal prepass, the game's passes after it and the
/// deferred G-buffer pass.
const fn completes_depth_prefix(slot: PassSlot) -> bool {
    matches!(
        slot,
        PassSlot::DepthNormalPrepass
            | PassSlot::Game(GamePlace::AfterDepthPrepass | GamePlace::AfterDeferredGbuffer)
            | PassSlot::DeferredGbuffer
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
    let targets = scene_colors(passes, None);
    for (index, pass) in passes.iter().enumerate() {
        let scene_resolve = pass.slot == PassSlot::ReflectionResolve
            && pass
                .written()
                .iter()
                .any(|(resource, _)| targets.clone().any(|target| target == *resource));
        if let Some(needs) = passes[index + 1..].iter().find(|listed| {
            must_follow(pass.slot, listed.slot)
                || (scene_resolve && listed.slot == PassSlot::Opaque)
        }) {
            return Err(FrameError::StockOrder {
                pass: pass.entry(),
                needs: needs.entry(),
            });
        }
    }
    Ok(())
}

/// Stock alpha selects the scene colour first. Native writes can then use the stock
/// Opaque target. Declared reflection resolves still consider every Opaque colour
/// when there is no stock alpha.
pub(crate) fn scene_colors<'a>(
    passes: &'a [PassDeclaration],
    preferred_opaque: Option<&'a PassDeclaration>,
) -> impl Iterator<Item = ResourceRef> + Clone + 'a {
    let alpha = stock_alpha_pass(passes).map(|index| &passes[index]);
    // A depth-only stock Opaque is still the selected pass. It cannot make an
    // auxiliary colour the scene target just because it has no colour of its own.
    let selected = alpha
        .filter(|pass| pass.color.is_some())
        .or(preferred_opaque);
    selected
        .into_iter()
        .chain(
            passes
                .iter()
                .filter(move |pass| selected.is_none() && pass.slot == PassSlot::Opaque),
        )
        .filter_map(|pass| pass.color.as_ref().map(|color| color.resource))
}

fn stock_alpha_pass(passes: &[PassDeclaration]) -> Option<usize> {
    passes
        .iter()
        .position(|pass| pass.entry() == PassEntry::STOCK_MESH_ALPHA)
}

fn validate_stock_alpha(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    let Some(alpha) = stock_alpha_pass(passes) else {
        return Ok(());
    };
    let scene_color = passes[alpha].color.as_ref().map(|color| color.resource);
    if passes[alpha + 1..]
        .iter()
        .any(|pass| is_late_reflection_resolve(pass, scene_color, features))
    {
        return Err(LATE_ALPHA_REFLECTION);
    }
    Ok(())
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

/// For each depth written by Opaque, the first feature position that completes it.
/// Both declared and native readers use positions in the feature slice.
pub(crate) fn opaque_depth_writers(passes: &[PassDeclaration]) -> Vec<(ResourceRef, usize)> {
    let mut writers = Vec::new();
    for (index, pass) in passes.iter().enumerate() {
        if pass.slot == PassSlot::Opaque
            && let Some(depth) = pass.depth.as_ref().filter(|depth| !depth.read_only)
        {
            if let Some((_, last)) = writers
                .iter_mut()
                .find(|(resource, _)| *resource == depth.resource)
            {
                *last = index;
            } else {
                writers.push((depth.resource, index));
            }
        }
    }
    for (resource, last) in &mut writers {
        if let Some(prefix) = prefix_depth_writer(passes, *resource) {
            *last = (*last).min(prefix);
        }
    }
    writers
}

/// A pass that reads the depth Opaque draws with reads it complete: after the last depth-prefix
/// entry that writes it, or after every Opaque entry that writes it. A pass reads it by listing it among its feature's
/// reads or by testing against it through a read-only depth attachment; a pass that attaches it
/// for writing is a writer and is not held to this.
fn validate_opaque_depth(
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    for (resource, writer) in opaque_depth_writers(passes) {
        for pass in &passes[..=writer] {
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
