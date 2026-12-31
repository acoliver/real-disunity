//! The engine's deferred route: a game names the targets of its G-buffer, and the engine draws
//! the game-declared meshes into them with the game's material programs in the depth prefix.
mod frame_depth;
mod frame_source;
#[cfg(test)]
mod frame_source_animation_tests;
#[cfg(test)]
mod frame_source_tests;
pub(crate) use frame_depth::GbufferFrame;
pub use frame_source::{
    DeclaredChoiceConstants, DeclaredFrame, DeclaredFrameSource, DeclaredFrameView,
    DeclaredPoseLookup,
};
mod lighting;
pub(crate) mod lighting_inputs;
use super::object_runtime::declared_groups;
use lighting::Lighting;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, FeatureDeclaration, FeaturePass, FrameError, PassDeclaration,
    PassSlot, ResourceRef,
};
use worldrunner_render_program::binding::ResourceLayout;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::module::StageSource;
use worldrunner_render_program::runtime::ImportTable;

/// The depth the G-buffer pass tests and writes, its own until the lighting writes the scene's.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The G-buffer a game's deferred materials write: one frame-sized colour target per entry, at
/// the location of its position, named for the pass declaration. `with_frame_depth` requires a
/// checked, single-sample depth/normal prepass and cannot be combined with `with_depth_target`;
/// shared routes run in separate depth prefixes with their matching game writer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredRoute {
    targets: Vec<(&'static str, wgpu::TextureFormat)>,
    depth: Option<&'static str>,
    frame_depth: bool,
    lighting: Option<LightingStage>,
    lighting_vertex: Option<LightingStage>,
    lighting_imports: ImportTable,
    group_source: Option<frame_source::Source>,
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
            frame_depth: false,
            lighting: None,
            lighting_vertex: None,
            lighting_imports: ImportTable::new(),
            group_source: None,
        }
    }

    /// Selects the complete ordered group list and its per-choice constants from each active
    /// frame camera and the resident pose lookup.
    #[must_use]
    pub fn with_group_source(mut self, source: std::sync::Arc<dyn DeclaredFrameSource>) -> Self {
        self.group_source = Some(frame_source::Source(source));
        self
    }

    pub(super) fn has_group_source(&self) -> bool {
        self.group_source.is_some()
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

    /// Uses the frame's checked single-sample depth prepass as the G-buffer depth attachment.
    /// Shared routes and their G-buffer pass are included in separate prefixes. The option cannot
    /// be combined with [`Self::with_depth_target`]; planning reports that combination as an error.
    #[must_use]
    pub fn with_frame_depth(mut self) -> Self {
        self.frame_depth = true;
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
        if let Some(name) = self.depth.filter(|_| !self.frame_depth) {
            declarations.push((name, DEPTH_FORMAT));
        }
        declarations
    }

    fn check_options(&self) -> Result<(), FrameError> {
        if self.frame_depth && self.depth.is_some() {
            return Err(FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: "with_frame_depth and with_depth_target are mutually exclusive".into(),
            });
        }
        Ok(())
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
    selected_frame: parking_lot::RwLock<Option<std::sync::Arc<DeclaredFrame>>>,
    /// The targets made for the frame size last planned, shared with any handle a game
    /// inventory borrows from, so a resize replaces what every borrow sees.
    targets: std::sync::Arc<parking_lot::RwLock<Option<Targets>>>,
    lighting: parking_lot::RwLock<Option<Lighting>>,
}

#[derive(Debug)]
pub(crate) struct Targets {
    size: [u32; 2],
    colors: Vec<(AttachmentView, Tracked<wgpu::Texture>)>,
    depth: Option<(AttachmentView, Tracked<wgpu::Texture>)>,
}

impl Targets {
    /// The attachment views of the route's colour targets, in location order.
    pub(crate) fn colors(&self) -> Vec<AttachmentView> {
        self.colors.iter().map(|(view, _)| view.clone()).collect()
    }

    pub(crate) fn depth(&self) -> Option<AttachmentView> {
        self.depth.as_ref().map(|(view, _)| view.clone())
    }

    fn matches(&self, route: &DeferredRoute, size: [u32; 2]) -> bool {
        self.size == size
            && self.depth.is_none() == route.frame_depth
            && self
                .colors
                .iter()
                .map(|(view, _)| (view.resource().name, view.format()))
                .eq(route.targets.iter().copied())
            && self.depth.as_ref().is_none_or(|(view, _)| {
                view.resource().name == route.depth.unwrap_or("deferred G-buffer depth")
                    && view.format() == DEPTH_FORMAT
            })
    }
}

fn target(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
    name: &'static str,
    format: wgpu::TextureFormat,
) -> Result<(AttachmentView, Tracked<wgpu::Texture>), ProgramError> {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        },
    )?;
    let view = AttachmentView::new(ResourceRef::new(name), &texture)?;
    Ok((view, texture))
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        route: &DeferredRoute,
        size: [u32; 2],
    ) -> Result<Self, ProgramError> {
        Ok(Self {
            size,
            colors: route
                .targets
                .iter()
                .map(|&(name, format)| target(device, census, size, name, format))
                .collect::<Result<_, _>>()?,
            depth: (!route.frame_depth)
                .then(|| {
                    target(
                        device,
                        census,
                        size,
                        route.depth.unwrap_or("deferred G-buffer depth"),
                        DEPTH_FORMAT,
                    )
                })
                .transpose()?,
        })
    }

    fn schedule(
        &self,
        borrowed: Option<&AttachmentView>,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) -> ResourceRef {
        let color = |view: &AttachmentView| {
            let mut attachment = crate::compositor::attachment(view.resource(), view, false);
            attachment.load = AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT);
            attachment
        };
        let mut pass = PassDeclaration::new(PassSlot::DeferredGbuffer);
        let mut colors = self.colors.iter().map(|(view, _)| color(view));
        pass.color = colors.next();
        pass.additional_colors = colors.collect();
        let view = borrowed.unwrap_or_else(|| &self.depth.as_ref().expect("private route").0);
        let mut depth = crate::compositor::attachment(view.resource(), view, true);
        if borrowed.is_some() {
            depth.load = AttachmentLoad::Load;
        }
        pass.depth = Some(depth);
        passes.push(pass);
        views.extend(self.colors.iter().map(|(view, _)| view.clone()));
        if let Some((owned, _)) = &self.depth {
            views.push(owned.clone());
        }
        let mut feature = FeaturePass::new(PassSlot::DeferredGbuffer);
        let mut formats = self.colors.iter().map(|(view, _)| view.format());
        feature.color_format = formats.next();
        feature.additional_color_formats = formats.collect();
        feature.depth_format = Some(view.format());
        feature.samples = 1;
        declaration.passes.push(feature);
        view.resource()
    }
}

impl Deferred {
    pub(super) fn with_slot(route: DeferredRoute, slot: &DeferredSlot) -> Self {
        Self {
            route,
            selected_frame: parking_lot::RwLock::new(None),
            targets: slot.shared(),
            lighting: parking_lot::RwLock::default(),
        }
    }

    pub(super) fn formats(&self) -> Vec<wgpu::TextureFormat> {
        self.route.formats()
    }

    pub(super) fn select_groups(
        &self,
        camera: &crate::frame::FrameUniform,
        poses: &dyn DeclaredPoseLookup,
    ) -> Result<Option<DeclaredFrame>, FrameError> {
        let Some(source) = &self.route.group_source else {
            return Ok(None);
        };
        source
            .0
            .select(&DeclaredFrameView {
                camera,
                animation_time: camera.animation_time(),
                poses,
            })
            .map(Some)
            .map_err(|error| frame_source::selection_error(&error))
    }

    pub(crate) fn selected_frame(&self) -> Option<std::sync::Arc<DeclaredFrame>> {
        self.selected_frame.read().clone()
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
            Some(targets) if targets.matches(&self.route, size) => targets,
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

    /// Adds the G-buffer pass to `frame`, making its targets when the size changed. The caller has
    /// checked the route options and, for a route on frame depth, the depth in `frame`.
    ///
    /// # Errors
    /// Refuses a lit route in a frame whose opaque pass is absent or lacks its colour or depth,
    /// and targets the census has no room for. The frame is unchanged then.
    pub(super) fn plan(
        &self,
        (device, census): (&wgpu::Device, &MemoryCensus),
        frame: &GbufferFrame,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) -> Result<(), FrameError> {
        let lit = self
            .route
            .lighting
            .is_some()
            .then(|| lighting::lighting_attachments(passes, views, frame.depth.as_ref()))
            .transpose()?;
        self.with_targets(device, census, frame.size, |targets| {
            let sampled = targets.schedule(frame.depth.as_ref(), passes, views, declaration);
            if let Some(attachments) = lit {
                Self::schedule_lighting(targets, attachments, sampled, passes, declaration);
            }
        })
        .map_err(|error| frame_depth::deferred_gbuffer_error(&error))
    }

    /// Adds the lighting pass, which takes over the load of the opaque pass's `color` and `depth`.
    ///
    /// SSAO and SSR read the depth prefix before lighting, so deferred surfaces are not visible
    /// to those screen-space effects yet.
    fn schedule_lighting(
        targets: &Targets,
        attachments: lighting::LightingAttachments,
        sampled: ResourceRef,
        passes: &mut Vec<PassDeclaration>,
        declaration: &mut FeatureDeclaration,
    ) {
        let lighting::LightingAttachments {
            color,
            mut depth,
            alias,
        } = attachments;
        if let Some(opaque) = passes.iter_mut().find(|pass| pass.slot == PassSlot::Opaque) {
            for attachment in [&mut opaque.color, &mut opaque.depth].into_iter().flatten() {
                attachment.load = AttachmentLoad::Load;
            }
        }
        depth.read_only = alias;
        if alias {
            depth.load = AttachmentLoad::Load;
            depth.store = wgpu::StoreOp::Store;
        }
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
                .chain(std::iter::once(sampled)),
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
                    .chain(targets.depth.iter().map(|(_, texture)| (**texture).clone()))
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
                .or_else(|| {
                    (self.route.depth == Some(name))
                        .then(|| targets.depth())
                        .flatten()
                })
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
                .or_else(|| {
                    (self.route.depth == Some(name))
                        .then(|| {
                            targets
                                .depth
                                .as_ref()
                                .map(|(_, texture)| (**texture).clone())
                        })
                        .flatten()
                })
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
        if !self.has_frame_source() {
            self.objects.restore_registered_groups();
        }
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
        deferred.route.check_options()?;
        if deferred.route.frame_depth {
            return Err(worldrunner_render_post::FrameError::UnsupportedEffect(
                "shared deferred target preparation requires a checked frame",
            ));
        }
        deferred
            .prepare_targets(device, &self.instances.census, size)
            .map_err(|error| frame_depth::deferred_gbuffer_error(&error))
    }

    /// Adds the G-buffer pass of the scene's deferred route, when it has one, to a frame of
    /// `size`.
    #[cfg(test)]
    pub(crate) fn plan_gbuffer(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut FeatureDeclaration,
    ) -> Result<(), FrameError> {
        self.plan_route(
            device,
            &GbufferFrame { size, depth: None },
            passes,
            views,
            declaration,
        )
    }

    /// Prepares the game pipelines the G-buffer pass draws `frame` with, in the winding of its
    /// camera, before the pass opens.
    ///
    /// # Errors
    /// Fails when the runtime refuses a game's program, set or pipeline.
    pub(crate) fn prepare_gbuffer(
        &self,
        pipelines: &crate::renderer::ScenePipelines,
        frame: &crate::frame::FrameUniform,
        mode: crate::renderer::depth::DepthMode,
    ) -> Result<(), FrameError> {
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        let context = self
            .selected_pipelines(pipelines, frame)
            .object_context()
            .gbuffer(&deferred.formats(), mode);
        let (objects, indices) = (&self.objects, &self.instances.pipelines);
        if deferred.route.has_group_source() {
            declared_groups::prepare_every_choice(objects, &context, indices)?;
        }
        declared_groups::prepare_registered_group_pipelines(objects, &context, indices)?;
        self.prepare_declared_context(&context)
    }

    /// Draws the game-declared meshes into the G-buffer pass, with the G-buffer context of the
    /// camera's object pipelines. Returns the instance groups it drew.
    pub(crate) fn draw_gbuffer(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &crate::renderer::ScenePipelines,
        mode: crate::renderer::depth::DepthMode,
    ) -> Result<super::DrawCount, worldrunner_render_post::FrameError> {
        let deferred = self.deferred.as_ref().ok_or_else(|| {
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: "G-buffer route is absent".to_owned(),
            }
        })?;
        let context = self
            .selected_pipelines(pipelines, &self.drawing_uniform())
            .object_context()
            .gbuffer(&deferred.formats(), mode);
        if mode == crate::renderer::depth::DepthMode::Prepass {
            pass.set_stencil_reference(crate::renderer::depth::DEFERRED_STENCIL);
        }
        self.draw_objects_prepared(pass, &self.drawing_frame_group(), &context)
            .map(|drawn| drawn.groups)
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
