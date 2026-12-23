//! Storage and frame-state accounting for declared game targets.
use super::{
    AllocationSet, AttachmentView, Backing, FrameEffect, FrameError, PassDeclaration, PlanMemo,
    PrepareContext, ResourceRef, RouteTarget, RouteViewFn, Source, SubresourceWrite,
    TargetDeclaration, WriteKey,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// The textures behind every declared target of one renderer generation. A generation's store
/// is made privately, from the store of the generation it replaces, and becomes the renderer's
/// only once the whole generation is built, so a replacement that fails leaves the live
/// renderer's store untouched. A backing whose declaration is unchanged is shared with the
/// previous generation, together with what a submitted frame wrote to it.

#[derive(Default)]
pub(crate) struct TargetStore {
    pub(crate) backings: Vec<Arc<Backing>>,
    /// Route targets this store borrows instead of allocating: one entry per declaration
    /// naming a route target, in declaration order.
    route_targets: Vec<RouteTarget>,
    /// Textures created so far in the lineage this store continues.
    created: u64,
    /// Native views made so far for the textures of the lineage this store continues.
    pub(crate) views: Arc<AtomicU64>,
    /// The plans `plan_pass` computed for the generation this store belongs to, shared by every
    /// [`GameTargets`] of it, so a renderer replacement that keeps the store keeps its plans.
    pub(super) plan_memo: Arc<PlanMemo>,
}

impl TargetStore {
    /// Decides which backing each declaration gets: the previous generation's when its
    /// declaration (every field, with the extent it resolves to) is identical, a new texture
    /// otherwise. The allocation inventory and the store are both made from this one decision.
    fn place(
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
    ) -> Vec<(Source, [u32; 2])> {
        let mut next = previous.map_or(0, |store| store.created);
        declarations
            .iter()
            .map(|declaration| {
                let extent = declaration.extent_in(frame);
                let kept = previous.and_then(|store| {
                    store.backings.iter().find(|backing| {
                        backing.declaration == *declaration && backing.extent == extent
                    })
                });
                let source = kept.map_or_else(
                    || {
                        next += 1;
                        Source::Fresh(next - 1)
                    },
                    |backing| Source::Kept(backing.clone()),
                );
                (source, extent)
            })
            .collect()
    }

    /// Adds the storage the declarations need to `set`: each kept backing as the one it
    /// already is, so it counts once across generations, and each new texture as storage of its
    /// own, which counts beside the old one until that retires. A declaration naming a route
    /// target adds nothing: the route allocates that texture, counted under the route's owner.
    pub(crate) fn allocate(
        set: &mut AllocationSet,
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
        borrowed: &[&'static str],
    ) {
        let placed = Self::place(previous, declarations, frame);
        for (declaration, (source, extent)) in declarations.iter().zip(placed) {
            if borrowed.contains(&declaration.name) {
                continue;
            }
            let serial = match source {
                Source::Kept(backing) => backing.serial,
                Source::Fresh(serial) => serial,
            };
            set.backing_texture(
                declaration.name,
                serial,
                [extent[0], extent[1], declaration.layers],
                declaration.format,
                [declaration.mips, 1],
            );
        }
    }

    /// Whether `declaration` names a route target, so the store borrows it instead of
    /// allocating a backing.
    fn borrows(declaration: &TargetDeclaration, borrowed: &[&'static str]) -> bool {
        borrowed.contains(&declaration.name)
    }

    /// Makes the store of a generation of `frame` texels from `previous`, creating the textures
    /// no previous backing serves. Nothing about `previous` changes. A declaration naming a
    /// route target gets a [`RouteTarget`] borrow, not a backing, so the game store never
    /// allocates a second texture under the route's name.
    #[cfg(test)]
    pub(crate) fn build(
        device: &wgpu::Device,
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
    ) -> Self {
        Self::build_with_route(device, previous, declarations, frame, &[], None)
    }

    /// Makes a store that borrows the route targets named in `borrowed`, resolving each
    /// borrow through `route`, a generation-bound lookup of the route's current views.
    pub(crate) fn build_with_route(
        device: &wgpu::Device,
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
        borrowed: &[&'static str],
        route: Option<&RouteViewFn>,
    ) -> Self {
        let placed = Self::place(previous, declarations, frame);
        let mut created = previous.map_or(0, |store| store.created);
        let views = previous.map_or_else(Arc::default, |store| store.views.clone());
        let mut backings = Vec::new();
        let mut route_targets = Vec::new();
        for (declaration, (source, extent)) in declarations.iter().zip(placed) {
            if Self::borrows(declaration, borrowed) {
                let source = route.cloned().unwrap_or_else(|| RouteViewFn::new(|_| None));
                route_targets.push(RouteTarget::new(declaration.clone(), source));
                continue;
            }
            match source {
                Source::Kept(backing) => backings.push(backing),
                Source::Fresh(serial) => {
                    created += 1;
                    backings.push(Arc::new(Backing::create(
                        device,
                        declaration,
                        extent,
                        serial,
                        views.clone(),
                    )));
                }
            }
        }
        Self {
            backings,
            route_targets,
            created,
            views,
            plan_memo: Arc::default(),
        }
    }

    pub(crate) fn created(&self) -> u64 {
        self.created
    }

    /// Every texture of the store, which the frame's passes may write, with the initial version
    /// the frame imports it at: the one [`Self::view`] declares to the stock compile, which is
    /// `Some(0)` for a persistent backing a submitted frame had written when the frame started
    /// and `None` otherwise.
    pub(crate) fn imports(&self) -> Vec<(&wgpu::Texture, Option<u32>)> {
        self.backings
            .iter()
            .map(|backing| (&backing.texture, backing.initialized().then_some(0)))
            .collect()
    }

    /// The current textures of the route targets this store borrows.
    pub(crate) fn route_textures(&self) -> Vec<wgpu::Texture> {
        self.route_targets
            .iter()
            .filter_map(RouteTarget::texture)
            .collect()
    }

    /// The keys of the retained-state bookkeeping a frame publishes for the persistent backings.
    pub(crate) fn write_keys(&self) -> Vec<WriteKey> {
        self.backings
            .iter()
            .filter(|backing| backing.persistent())
            .map(Backing::write_key)
            .collect()
    }

    pub(crate) fn backing(&self, name: &str) -> Option<&Arc<Backing>> {
        self.backings
            .iter()
            .find(|backing| backing.declaration.name == name)
    }

    pub(crate) fn texture(&self, name: &str) -> Option<wgpu::Texture> {
        self.backing(name)
            .map(|backing| backing.texture.clone())
            .or_else(|| self.route_target(name).and_then(RouteTarget::texture))
    }

    /// The route target this store borrows under `name`, when the declaration named one.
    pub(crate) fn route_target(&self, name: &str) -> Option<&RouteTarget> {
        self.route_targets
            .iter()
            .find(|target| target.name() == name)
    }

    /// Whether `name` is a route target this store borrows.
    pub(crate) fn is_route_target(&self, name: &str) -> bool {
        self.route_target(name).is_some()
    }

    pub(crate) fn view(&self, resource: ResourceRef) -> Result<AttachmentView, FrameError> {
        if let Some(target) = self.route_target(resource.name) {
            return target
                .current()
                .ok_or(FrameError::AttachmentView(resource))?
                .with_resource(resource);
        }
        let backing = self
            .backing(resource.name)
            .ok_or(FrameError::AttachmentView(resource))?;
        let view = backing.attachment(resource)?;
        Ok(if backing.is_written(resource.layer, resource.mip) {
            view.with_retained_contents()
        } else if backing.initialized() {
            view.with_initialized_allocation()
        } else {
            view
        })
    }

    pub(crate) fn written(&self, name: &str, layer: u32) -> bool {
        self.backing(name)
            .is_some_and(|backing| backing.is_layer_written(layer))
    }

    pub(crate) fn mip_written(&self, name: &str, layer: u32, mip: u32) -> bool {
        self.backing(name)
            .is_some_and(|backing| backing.is_written(layer, mip))
    }

    /// The number of mips of the target `name`, or `None` for a name no declaration made.
    pub(crate) fn mips(&self, name: &str) -> Option<u32> {
        self.backing(name)
            .map(|backing| backing.declaration.mips)
            .or_else(|| self.route_target(name).map(RouteTarget::mips))
    }

    /// The declared targets of the store, in order, as the plan memo keys on them. A route
    /// target contributes its name, format and current extent, so a resize that replaces the
    /// route's textures changes the key and replans the passes that borrow them.
    pub(crate) fn backing_shapes(&self) -> Vec<super::super::plan_memo::TargetShape> {
        self.backings
            .iter()
            .map(|backing| super::super::plan_memo::TargetShape::of(backing))
            .chain(self.route_targets.iter().map(|target| {
                super::super::plan_memo::TargetShape::route(
                    target.name(),
                    target.format(),
                    target.extent(),
                )
            }))
            .collect()
    }

    /// The persistent backing of `texture`, by its position in the store.
    fn persistent_index(&self, texture: &wgpu::Texture) -> Option<usize> {
        self.backings
            .iter()
            .position(|backing| backing.persistent() && backing.texture == *texture)
    }

    /// What the frame being prepared leaves in the persistent targets of this store, by exact
    /// backing: for each mip of each layer, whether the last write stored its contents. The
    /// frame's prepared writes come first and always store; an attachment or a compute pass's
    /// storage write of the subresource later decides.
    /// A stock attachment that shares a target's name is another texture and counts for nothing.
    pub(crate) fn frame_effects(&self, context: &PrepareContext<'_>) -> Vec<FrameEffect> {
        let mut last = BTreeMap::new();
        for view in context.prepared_views() {
            if let Some(index) = self.persistent_index(view.texture()) {
                let resource = view.resource();
                last.insert((index, resource.layer, resource.mip), true);
            }
        }
        for (resource, stored) in context.passes().iter().flat_map(PassDeclaration::written) {
            let Ok(view) = context.resource(resource) else {
                continue;
            };
            let Some(index) = self.persistent_index(view.texture()) else {
                continue;
            };
            last.insert((index, resource.layer, resource.mip), stored);
        }
        let mut effects: Vec<FrameEffect> = Vec::new();
        for ((index, layer, mip), stored) in last {
            let backing = &self.backings[index];
            match effects.last_mut() {
                Some(effect) if Arc::ptr_eq(&effect.backing, backing) => {
                    effect.written.push(SubresourceWrite { layer, mip, stored });
                }
                _ => effects.push(FrameEffect {
                    backing: backing.clone(),
                    written: vec![SubresourceWrite { layer, mip, stored }],
                }),
            }
        }
        effects
    }
}
