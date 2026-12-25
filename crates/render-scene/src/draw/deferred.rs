//! The engine's deferred route: a game names the targets of its G-buffer, and the engine draws
//! the game-declared meshes into them with the game's material programs in the depth prefix.
mod lighting;
pub(crate) mod lighting_inputs;
use lighting::Lighting;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, FeatureDeclaration, FeaturePass,
    FrameError, PassDeclaration, PassEntry, PassSlot, ResourceRef,
};
use worldrunner_render_program::binding::ResourceLayout;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::module::StageSource;
use worldrunner_render_program::runtime::ImportTable;

/// The depth the G-buffer pass tests and writes, its own until the lighting writes the scene's.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The G-buffer a game's deferred materials write: one frame-sized colour target per entry, at
/// the location of its position, named for the pass declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredRoute {
    targets: Vec<(&'static str, wgpu::TextureFormat)>,
    depth: Option<&'static str>,
    lighting: Option<LightingStage>,
    lighting_vertex: Option<LightingStage>,
    lighting_imports: ImportTable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LightingStage {
    source: StageSource,
    entry: &'static str,
    resources: ResourceLayout,
}

impl DeferredRoute {
    /// A route whose G-buffer has `targets`, in location order.
    ///
    /// # Panics
    /// When `targets` is empty: a G-buffer has at least one target.
    #[must_use]
    pub fn new(targets: Vec<(&'static str, wgpu::TextureFormat)>) -> Self {
        assert!(!targets.is_empty(), "a G-buffer has at least one target");
        Self {
            targets,
            depth: None,
            lighting: None,
            lighting_vertex: None,
            lighting_imports: ImportTable::new(),
        }
    }

    /// Names the G-buffer depth so game passes can borrow it as their depth target.
    ///
    /// A game declares a `Depth32Float` target of this name. The G-buffer pass loads what a game
    /// pass before it wrote there, and clears the depth otherwise.
    #[must_use]
    pub fn with_depth_target(mut self, name: &'static str) -> Self {
        assert!(
            self.targets.iter().all(|(color, _)| *color != name),
            "deferred route depth name must differ from every colour target"
        );
        self.depth = Some(name);
        self
    }

    /// Adds the game's fragment stage for lighting the G-buffer targets.
    #[must_use]
    pub fn with_lighting(
        mut self,
        source: StageSource,
        entry: &'static str,
        resources: ResourceLayout,
    ) -> Self {
        self.lighting = Some(LightingStage {
            source,
            entry,
            resources,
        });
        self
    }

    /// Replaces the engine's full-screen vertex stage of the lighting pass with the game's. The
    /// engine still draws three vertices with no vertex buffer; the stage places the triangle
    /// `(-1, -1)`, `(3, -1)`, `(-1, 3)` by vertex index at depth 1, and reads its resources
    /// from set 1 like the fragment stage.
    #[must_use]
    pub fn with_lighting_vertex(
        mut self,
        source: StageSource,
        entry: &'static str,
        resources: ResourceLayout,
    ) -> Self {
        self.lighting_vertex = Some(LightingStage {
            source,
            entry,
            resources,
        });
        self
    }

    /// Lends the lighting pass the game's own resources, imported by the semantics in
    /// `imports` beside the engine's `deferred.*` and `scene.*` inputs, which take precedence.
    /// The game keeps the resources alive and rewrites buffer contents each frame; a resource
    /// whose identity changes needs the route set again.
    #[must_use]
    pub fn with_lighting_imports(mut self, imports: ImportTable) -> Self {
        self.lighting_imports = imports;
        self
    }

    /// The formats of the targets, in location order.
    pub(crate) fn formats(&self) -> Vec<wgpu::TextureFormat> {
        self.targets.iter().map(|(_, format)| *format).collect()
    }

    /// The declared G-buffer targets, in location order, for a game inventory that borrows
    /// them: the names and formats only, without the textures a frame plans.
    pub(crate) fn declarations(&self) -> Vec<(&'static str, wgpu::TextureFormat)> {
        let mut declarations = self.targets.clone();
        if let Some(name) = self.depth {
            declarations.push((name, DEPTH_FORMAT));
        }
        declarations
    }

    /// A fresh shared slot for this route and the handle a renderer generation borrows
    /// through it. A resident `Deferred` built with `set_deferred_route_with_slot` shares
    /// this slot, so the handle sees the targets a frame plans.
    pub fn shared_slot(&self) -> (DeferredSlot, crate::compositor::RouteHandle) {
        let slot = DeferredSlot::default();
        let handle = crate::compositor::RouteHandle::from_route(self.declarations(), slot.shared());
        (slot, handle)
    }
}

/// The shared target slot of one deferred route, held by the resident `Deferred` and by
/// every handle a renderer generation borrows through it.
#[derive(Clone, Debug, Default)]
pub struct DeferredSlot(std::sync::Arc<parking_lot::RwLock<Option<Targets>>>);

impl DeferredSlot {
    pub(crate) fn shared(&self) -> std::sync::Arc<parking_lot::RwLock<Option<Targets>>> {
        self.0.clone()
    }
}

/// The route and the targets made for the frame size last planned.
#[derive(Debug)]
pub(crate) struct Deferred {
    route: DeferredRoute,
    /// The targets made for the frame size last planned, shared with any handle a game
    /// inventory borrows from, so a resize replaces what every borrow sees.
    targets: std::sync::Arc<parking_lot::RwLock<Option<Targets>>>,
    lighting: parking_lot::RwLock<Option<Lighting>>,
}

#[derive(Debug)]
pub(crate) struct Targets {
    size: [u32; 2],
    colors: Vec<(AttachmentView, Tracked<wgpu::Texture>)>,
    depth: (AttachmentView, Tracked<wgpu::Texture>),
}

impl Targets {
    /// The attachment views of the route's colour targets, in location order.
    pub(crate) fn colors(&self) -> Vec<AttachmentView> {
        self.colors.iter().map(|(view, _)| view.clone()).collect()
    }

    pub(crate) fn depth(&self) -> AttachmentView {
        self.depth.0.clone()
    }
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        route: &DeferredRoute,
        size: [u32; 2],
    ) -> Result<Self, ProgramError> {
        let target = |name: &'static str, format, usage| -> Result<_, ProgramError> {
            let texture = census.create_texture(
                device,
                name,
                ResourceClass::RenderTarget,
                &wgpu::TextureDescriptor {
                    label: Some(name),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                },
            )?;
            let view = AttachmentView::new(ResourceRef::new(name), &texture)?;
            Ok((view, texture))
        };
        let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        Ok(Self {
            size,
            colors: route
                .targets
                .iter()
                .map(|&(name, format)| target(name, format, sampled))
                .collect::<Result<_, _>>()?,
            depth: target(
                route.depth.unwrap_or("deferred G-buffer depth"),
                DEPTH_FORMAT,
                sampled,
            )?,
        })
    }

    fn schedule(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) {
        let color = |view: &AttachmentView| {
            let mut attachment = crate::compositor::attachment(view.resource(), view, false);
            attachment.load = AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT);
            attachment
        };
        let mut pass = PassDeclaration::new(PassSlot::DeferredGbuffer);
        let mut colors = self.colors.iter().map(|(view, _)| color(view));
        pass.color = colors.next();
        pass.additional_colors = colors.collect();
        pass.depth = Some(crate::compositor::attachment(
            self.depth.0.resource(),
            &self.depth.0,
            true,
        ));
        passes.push(pass);
        views.extend(self.colors.iter().map(|(view, _)| view.clone()));
        views.push(self.depth.0.clone());
        let mut feature = FeaturePass::new(PassSlot::DeferredGbuffer);
        let mut formats = self.colors.iter().map(|(view, _)| view.format());
        feature.color_format = formats.next();
        feature.additional_color_formats = formats.collect();
        feature.depth_format = Some(DEPTH_FORMAT);
        feature.samples = 1;
        declaration.passes.push(feature);
    }
}

/// The colour and depth the opaque pass of `passes` declares.
fn lighting_attachments(
    passes: &[PassDeclaration],
) -> Result<(AttachmentDeclaration, AttachmentDeclaration), FrameError> {
    let entry = PassEntry::new(PassSlot::Opaque);
    let Some(opaque) = passes.iter().find(|pass| pass.slot == PassSlot::Opaque) else {
        return Err(FrameError::MissingPass(entry));
    };
    match (&opaque.color, &opaque.depth) {
        (Some(color), Some(depth)) => Ok((color.clone(), depth.clone())),
        _ => Err(FrameError::AttachmentContract(entry)),
    }
}

impl Deferred {
    pub(super) fn with_slot(route: DeferredRoute, slot: &DeferredSlot) -> Self {
        Self {
            route,
            targets: slot.shared(),
            lighting: parking_lot::RwLock::default(),
        }
    }

    pub(super) fn formats(&self) -> Vec<wgpu::TextureFormat> {
        self.route.formats()
    }

    /// Makes the route's targets for a frame of `size`, unless they already have that size.
    fn prepare_targets(
        &self,
        device: &wgpu::Device,
        census: &MemoryCensus,
        size: [u32; 2],
    ) -> Result<(), ProgramError> {
        self.with_targets(device, census, size, |_| ())
    }

    /// Hands `read` the route's targets for a frame of `size`, making them when the size changed.
    /// The old targets stay when making new ones fails.
    fn with_targets<R>(
        &self,
        device: &wgpu::Device,
        census: &MemoryCensus,
        size: [u32; 2],
        read: impl FnOnce(&Targets) -> R,
    ) -> Result<R, ProgramError> {
        let mut held = self.targets.write();
        let targets = match held.take() {
            Some(targets) if targets.size == size => targets,
            old => match Targets::new(device, census, &self.route, size) {
                Ok(targets) => targets,
                Err(error) => {
                    *held = old;
                    return Err(error);
                }
            },
        };
        Ok(read(held.insert(targets)))
    }

    /// Adds the G-buffer pass to a frame of `size`, making its targets when the size changed.
    ///
    /// # Errors
    /// Refuses a lit route in a frame whose opaque pass is absent or lacks its colour or depth,
    /// and targets the census has no room for. The frame is unchanged then.
    pub(super) fn plan(
        &self,
        (device, census): (&wgpu::Device, &MemoryCensus),
        size: [u32; 2],
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) -> Result<(), FrameError> {
        let lit = self
            .route
            .lighting
            .is_some()
            .then(|| lighting_attachments(passes))
            .transpose()?;
        self.with_targets(device, census, size, |targets| {
            targets.schedule(passes, views, declaration);
            if let Some(attachments) = lit {
                Self::schedule_lighting(targets, attachments, passes, declaration);
            }
        })
        .map_err(|error| FrameError::FeaturePreparation {
            feature: "deferred G-buffer",
            reason: error.to_string(),
        })
    }

    /// Adds the lighting pass, which takes over the load of the opaque pass's `color` and `depth`.
    ///
    /// SSAO and SSR read the depth prefix before lighting, so deferred surfaces are not visible
    /// to those screen-space effects yet.
    fn schedule_lighting(
        targets: &Targets,
        (color, mut depth): (AttachmentDeclaration, AttachmentDeclaration),
        passes: &mut Vec<PassDeclaration>,
        declaration: &mut FeatureDeclaration,
    ) {
        if let Some(opaque) = passes.iter_mut().find(|pass| pass.slot == PassSlot::Opaque) {
            for attachment in [&mut opaque.color, &mut opaque.depth].into_iter().flatten() {
                attachment.load = AttachmentLoad::Load;
            }
        }
        depth.read_only = false;
        let mut feature = FeaturePass::new(PassSlot::DeferredLighting);
        feature.color_format = Some(color.format);
        feature.depth_format = Some(depth.format);
        feature.samples = color.samples;
        let mut lighting = PassDeclaration::new(PassSlot::DeferredLighting);
        lighting.color = Some(color);
        lighting.depth = Some(depth);
        // The G-buffer views are already in `views` from the G-buffer pass.
        passes.push(lighting);
        feature.reads.extend(
            targets
                .colors
                .iter()
                .map(|(view, _)| view.resource())
                .chain(std::iter::once(targets.depth.0.resource())),
        );
        declaration.passes.push(feature);
    }

    /// The texture of G-buffer target `index`, once a frame planned it.
    #[cfg(test)]
    pub(super) fn texture(&self, index: usize) -> Option<wgpu::Texture> {
        self.targets
            .read()
            .as_ref()
            .and_then(|targets| targets.colors.get(index))
            .map(|(_, texture)| (**texture).clone())
    }

    /// The G-buffer targets a frame planned, for a capture write contract.
    pub(crate) fn gbuffer_textures(&self) -> Vec<wgpu::Texture> {
        self.targets
            .read()
            .as_ref()
            .map_or_else(Vec::new, |targets| {
                targets
                    .colors
                    .iter()
                    .map(|(_, texture)| (**texture).clone())
                    .chain(std::iter::once((*targets.depth.1).clone()))
                    .collect()
            })
    }

    /// The attachment view of the route target `name`, made for the frame size last planned.
    /// The view is generation-bound: a resize replaces the targets, and this returns the new
    /// one. `None` when the route does not declare `name` or no frame planned it yet.
    pub(crate) fn route_view(&self, name: &str) -> Option<AttachmentView> {
        self.targets.read().as_ref().and_then(|targets| {
            targets
                .colors
                .iter()
                .find(|(view, _)| view.resource().name == name)
                .map(|(view, _)| view.clone())
                .or_else(|| (self.route.depth == Some(name)).then(|| targets.depth()))
        })
    }

    /// The texture of the route target `name`, made for the frame size last planned.
    /// `None` when the route does not declare `name` or no frame planned it yet.
    pub(crate) fn route_texture(&self, name: &str) -> Option<wgpu::Texture> {
        self.targets.read().as_ref().and_then(|targets| {
            targets
                .colors
                .iter()
                .find(|(view, _)| view.resource().name == name)
                .map(|(_, texture)| (**texture).clone())
                .or_else(|| (self.route.depth == Some(name)).then(|| (*targets.depth.1).clone()))
        })
    }
}

impl super::SceneGpu {
    /// Takes `route` as the scene's deferred route, or drops it: from the next frame the engine
    /// G-buffer pass draws the game-declared meshes into its targets.
    pub fn set_deferred_route(&mut self, route: Option<DeferredRoute>) {
        self.set_deferred_route_with_slot(route, None);
    }

    /// Takes `route` as the scene's deferred route, or drops it, reusing `slot` for the
    /// targets when given. A slot prepared before the renderer generation builds keeps the
    /// textures a game inventory borrows for that generation.
    pub fn set_deferred_route_with_slot(
        &mut self,
        route: Option<DeferredRoute>,
        slot: Option<DeferredSlot>,
    ) {
        self.declared_route.clone_from(&route);
        self.deferred = route.map(|route| Deferred::with_slot(route, &slot.unwrap_or_default()));
    }

    /// The deferred route's shared target slot, for a renderer generation that borrows the
    /// route's targets. `None` when the scene has no route.
    pub fn deferred_slot(&self) -> Option<DeferredSlot> {
        self.deferred
            .as_ref()
            .map(|deferred| DeferredSlot(deferred.targets.clone()))
    }

    /// Registers the route on a renderer generation, so a game inventory installed on it
    /// borrows the route's targets instead of allocating its own. Call this before the
    /// inventory installs; the borrows read the route's current views through the handle,
    /// so a resize that replaces the route's targets is seen by the next lookup.
    pub fn register_deferred_route(&self, renderer: &mut crate::compositor::FrameRenderer) {
        if let Some(deferred) = &self.deferred {
            renderer.game.route = Some(crate::compositor::RouteHandle::from_route(
                deferred.route.declarations(),
                deferred.targets.clone(),
            ));
        }
    }

    /// A handle over this scene's route slot, for a renderer generation built before the
    /// resident scene registers its route. `None` when the scene has no route.
    pub fn route_handle(&self) -> Option<crate::compositor::RouteHandle> {
        self.deferred.as_ref().map(|deferred| {
            crate::compositor::RouteHandle::from_route(
                deferred.route.declarations(),
                deferred.targets.clone(),
            )
        })
    }

    /// Refuses a multisampled scene that has a deferred route: the G-buffer targets are
    /// single-sample, so the route cannot match the scene's samples.
    pub(crate) fn refuse_multisampled_route(
        &self,
        samples: u32,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if self.deferred.is_some() && samples > 1 {
            return Err(worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: "multisampled scenes are not supported by the deferred route".to_owned(),
            });
        }
        Ok(())
    }

    pub(crate) fn has_deferred_lighting(&self) -> bool {
        self.deferred
            .as_ref()
            .is_some_and(|deferred| deferred.route.lighting.is_some())
    }

    /// Whether this scene has a registered deferred G-buffer route.
    pub fn has_deferred_route(&self) -> bool {
        self.deferred.is_some()
    }

    /// Makes the deferred route's targets for a frame of `size` before its depth prefix is
    /// encoded, since a game's prefix pass may write them ahead of the G-buffer pass.
    pub(crate) fn prepare_route_targets(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        deferred
            .prepare_targets(device, &self.instances.census, size)
            .map_err(
                |error| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "deferred G-buffer",
                    reason: error.to_string(),
                },
            )
    }

    /// Adds the G-buffer pass of the scene's deferred route, when it has one, to a frame of
    /// `size`.
    pub(crate) fn plan_gbuffer(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) -> Result<(), FrameError> {
        if let Some(deferred) = &self.deferred {
            deferred.plan(
                (device, &self.instances.census),
                size,
                passes,
                views,
                declaration,
            )?;
        }
        Ok(())
    }

    /// Prepares every registered group's G-buffer pipeline before the pass opens.
    ///
    /// # Errors
    /// Returns a feature-preparation error when a group's pipeline cannot be prepared.
    pub(crate) fn prepare_gbuffer_groups(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        let context = pipelines.object_context().gbuffer(&deferred.formats());
        super::object_runtime::declared_groups::prepare_registered_group_pipelines(
            &self.objects,
            &context,
            &self.instances.pipelines,
        )
    }

    /// Prepares the game pipelines the G-buffer pass draws with before the pass opens.
    ///
    /// # Errors
    /// Fails when the runtime refuses a game's program, set or pipeline.
    pub(crate) fn prepare_gbuffer(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
    ) -> Result<(), FrameError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        self.prepare_declared_context(&pipelines.object_context().gbuffer(&deferred.formats()))
    }

    /// Draws the game-declared meshes into the G-buffer pass, with the G-buffer context of the
    /// camera's object pipelines.
    pub(crate) fn draw_gbuffer(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &crate::renderer::ScenePipelines,
    ) -> Result<super::DrawnObjects, worldrunner_render_post::FrameError> {
        let deferred = self.deferred.as_ref().ok_or_else(|| {
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: "G-buffer route is absent".to_owned(),
            }
        })?;
        let context = pipelines.object_context().gbuffer(&deferred.formats());
        self.draw_objects_prepared(pass, &self.drawing_frame_group(), &context)
    }

    /// The texture of G-buffer target `index`, once a frame planned it.
    #[cfg(test)]
    pub(crate) fn gbuffer_texture(&self, index: usize) -> Option<wgpu::Texture> {
        self.deferred.as_ref()?.texture(index)
    }

    /// The G-buffer targets a frame planned, for a capture write contract.
    pub(crate) fn gbuffer_textures(&self) -> Vec<wgpu::Texture> {
        self.deferred
            .as_ref()
            .map_or_else(Vec::new, Deferred::gbuffer_textures)
    }

    /// The current attachment view of the route target `name`, for a game inventory that
    /// borrows it. `None` when no frame planned the route yet or the route does not
    /// declare `name`.
    pub fn route_view(&self, name: &str) -> Option<AttachmentView> {
        self.deferred
            .as_ref()
            .and_then(|deferred| deferred.route_view(name))
    }

    /// The route target names the scene's deferred route declares, in location order, for a
    /// game inventory that borrows them. Empty without a route.
    pub fn deferred_route_targets(&self) -> Vec<(&'static str, wgpu::TextureFormat)> {
        self.deferred
            .as_ref()
            .map_or_else(Vec::new, |deferred| deferred.route.declarations())
    }

    /// The texture of the route target `name`, made for the frame size last planned.
    /// `None` when the scene has no route, the route does not declare `name`, or no frame
    /// planned it yet.
    pub fn route_texture(&self, name: &str) -> Option<wgpu::Texture> {
        self.deferred
            .as_ref()
            .and_then(|deferred| deferred.route_texture(name))
    }
}
