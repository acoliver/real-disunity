//! Storage and frame-state accounting for declared game targets.
use super::{
    AllocationSet, AttachmentView, Backing, FrameEffect, FrameError, PassDeclaration, PlanMemo,
    PrepareContext, ResourceRef, RouteTarget, RouteViews, Source, SubresourceWrite,
    TargetDeclaration, WriteKey,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

static NEXT_BACKING_ID: AtomicU64 = AtomicU64::new(1);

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

/// The exact placements used for admission. Building consumes the plan so a fresh texture
/// keeps its budget identity when a later generation borrows it from the installed store.
pub(crate) struct TargetPlan {
    placements: Vec<(TargetDeclaration, Source, [u32; 2])>,
    created: u64,
    views: Arc<AtomicU64>,
}

impl TargetPlan {
    pub(crate) fn new(
        previous: Option<&TargetStore>,
        declarations: Vec<TargetDeclaration>,
        frame: [u32; 2],
        borrowed: &[&'static str],
    ) -> Self {
        let placements = declarations
            .into_iter()
            .map(|declaration| {
                let extent = declaration.extent_in(frame);
                let source = if borrowed.contains(&declaration.name) {
                    Source::Route
                } else {
                    let kept = previous.and_then(|store| {
                        store.backings.iter().find(|backing| {
                            backing.declaration == declaration && backing.extent == extent
                        })
                    });
                    kept.map_or_else(
                        || Source::Fresh(fresh_backing_id()),
                        |backing| Source::Kept(backing.clone()),
                    )
                };
                (declaration, source, extent)
            })
            .collect();
        Self {
            placements,
            created: previous.map_or(0, |store| store.created),
            views: previous.map_or_else(Arc::default, |store| store.views.clone()),
        }
    }

    pub(crate) fn allocate(&self, set: &mut AllocationSet) {
        let mut targets = AllocationSet::default();
        for (declaration, source, extent) in &self.placements {
            let serial = match source {
                Source::Kept(backing) => backing.serial,
                Source::Fresh(serial) => *serial,
                Source::Route => continue,
            };
            targets.backing_texture(
                declaration.name,
                serial,
                [extent[0], extent[1], declaration.layers],
                declaration.format,
                [declaration.mips, 1],
            );
        }
        set.extend(targets.counted_at_creation());
    }

    pub(crate) fn build(
        self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        route: Option<&RouteViews>,
    ) -> Result<TargetStore, worldrunner_render_gpu::census::MemoryRefusal> {
        let mut store = TargetStore {
            created: self.created,
            views: self.views,
            ..TargetStore::default()
        };
        for (declaration, source, extent) in self.placements {
            match source {
                Source::Route => {
                    let source = route.cloned().unwrap_or_else(|| RouteViews::new(|_| None));
                    store
                        .route_targets
                        .push(RouteTarget::new(declaration, source));
                }
                Source::Kept(backing) => store.backings.push(backing),
                Source::Fresh(serial) => {
                    let backing = Backing::create(
                        device,
                        &declaration,
                        extent,
                        serial,
                        store.views.clone(),
                        census,
                    )?;
                    store.created += 1;
                    store.backings.push(Arc::new(backing));
                }
            }
        }
        Ok(store)
    }
}

impl TargetStore {
    #[cfg(test)]
    pub(crate) fn build(
        device: &wgpu::Device,
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
    ) -> Self {
        Self::build_with_route(device, previous, declarations, frame, &[], None)
    }

    #[cfg(test)]
    pub(crate) fn build_with_route(
        device: &wgpu::Device,
        previous: Option<&Self>,
        declarations: &[TargetDeclaration],
        frame: [u32; 2],
        borrowed: &[&'static str],
        route: Option<&RouteViews>,
    ) -> Self {
        let census = worldrunner_render_gpu::census::MemoryCensus::new();
        TargetPlan::new(previous, declarations.to_vec(), frame, borrowed)
            .build(device, &census, route)
            .expect("test target allocation")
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
            .map(|backing| (&*backing.texture, backing.initialized().then_some(0)))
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
            .map(|backing| backing.texture.resource())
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
            .position(|backing| backing.persistent() && backing.texture.resource() == *texture)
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

fn fresh_backing_id() -> u64 {
    NEXT_BACKING_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .expect("target backing identity exhausted")
}

#[cfg(test)]
#[path = "store_allocation_regressions.rs"]
mod allocation_regressions;
