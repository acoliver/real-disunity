use super::presentation::CanvasCamera;
use super::{Canvas, CanvasMode, RectTransform, UiError, UiLayoutRules};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, World, WorldError};
use glam::{Mat4, UVec2, Vec2, Vec3};
use std::collections::BTreeMap;

/// Room reserved for an object's ancestor chain before walking it.
const ANCESTRY_CAPACITY: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct RectLayout {
    pub object: ObjectHandle,
    pub canvas: ObjectHandle,
    pub size: Vec2,
    pub pivot: Vec2,
    pub local_to_world: Mat4,
    pub corners: [Vec3; 4],
    pub screen_corners: Option<[Vec2; 4]>,
    /// Maps world points to screen pixels (x and y) on a screen-space canvas; `None` in world
    /// space.
    pub pixels_from_world: Option<Mat4>,
    /// The mode the rectangle is drawn in: its root canvas's, whatever a nested canvas's own.
    pub mode: CanvasMode,
    /// Camera component of the root screen-space camera canvas, when present.
    pub canvas_camera: Option<CanvasCamera>,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    /// Hierarchy preorder among resolved rectangles, with siblings in `World::children` order.
    pub hierarchy_order: usize,
    /// Inherited scroll viewport bounds in lower-left physical pixels.
    pub clip_bounds: Option<[Vec2; 2]>,
}

impl RectLayout {
    /// Shared ascending ordering for UI composition and hit testing. Later surfaces are on top.
    pub fn draw_order(&self) -> (i32, i32, usize) {
        (self.sorting_layer, self.sorting_order, self.hierarchy_order)
    }

    /// Whether the rectangle is drawn on the screen, as every rectangle under a screen-space
    /// canvas is. A frame presents one camera, so a canvas a separate UI camera renders is drawn
    /// over the presented camera's picture at its screen position, as the engine's choice.
    #[must_use]
    pub fn on_screen(&self) -> bool {
        self.pixels_from_world.is_some()
    }

    /// Where a point of the rectangle's local space is drawn: screen pixels counted from the
    /// lower left on a screen-space canvas, a point of the native world otherwise.
    #[must_use]
    pub fn drawn_point(&self, local: Vec3) -> Vec3 {
        self.drawn_world_point(self.local_to_world.transform_point3(local))
    }

    /// Where a point of the native world is drawn, as [`RectLayout::drawn_point`] for a point
    /// already in world space.
    #[must_use]
    pub fn drawn_world_point(&self, world: Vec3) -> Vec3 {
        self.pixels_from_world
            .map_or(world, |pixels| pixels.transform_point3(world))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiLayout {
    pub viewport: UVec2,
    pub rects: Vec<RectLayout>,
}
impl UiLayout {
    pub fn rect(&self, object: ObjectHandle) -> Option<&RectLayout> {
        self.rects.iter().find(|r| r.object == object)
    }
}

/// The size and pivot of a resolved rectangle, which scripts read whether or not the rectangle is
/// drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectExtent {
    pub size: Vec2,
    pub pivot: Vec2,
}

type UiInputs = (
    BTreeMap<ObjectHandle, RectTransform>,
    BTreeMap<ObjectHandle, Canvas>,
);

type UiParts = (
    BTreeMap<ObjectHandle, RectTransform>,
    BTreeMap<ObjectHandle, Canvas>,
    BTreeMap<ObjectHandle, Resolved>,
);

pub(super) fn check_viewport(viewport: UVec2) -> Result<(), WorldError> {
    if viewport.min_element() == 0 || viewport.max_element() > 16384 {
        return Err(UiError::InvalidViewport.into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Resolved {
    placement: UiPlacement,
    canvas: Option<(ObjectHandle, Canvas)>,
    root_canvas: Option<ObjectHandle>,
    visible: bool,
}

pub(super) struct UiNodeParts {
    pub(super) rect: Option<RectTransform>,
    pub(super) canvas: Option<Canvas>,
    pub(super) group: Option<super::CanvasGroup>,
}

#[derive(Clone, Copy)]
pub(super) struct UiPlacement {
    /// The `ui_parts_epoch` the placement was composed at, which lets an ancestry cache answer
    /// a placement read before an edit that changes what the placement reads.
    pub(super) parts_epoch: u64,
    is_rect: bool,
    size: Vec2,
    pivot: Vec2,
    pub(super) matrix: Mat4,
}

impl UiPlacement {
    pub(super) fn validate(self) -> Result<Self, WorldError> {
        if !self.size.is_finite() || !self.matrix.is_finite() {
            return Err(UiError::InvalidRect.into());
        }
        Ok(self)
    }
}

impl World {
    /// Returns text labels and their screen-space bounds for external session control.
    pub fn ui_labels(&self, viewport: [u32; 2]) -> Result<Vec<super::UiLabel>, WorldError> {
        super::labels::labels(self, viewport)
    }

    /// Resolves completed live state without mutating serialized local transforms.
    /// Resolves native menu rules in the same rectangle pass as authored transforms.
    pub fn ui_layout(
        &self,
        viewport: UVec2,
        rules: &UiLayoutRules,
    ) -> Result<UiLayout, WorldError> {
        let (rects, canvases, resolved) = self.resolve_ui(viewport, rules)?;
        let mut rects = self.ui_rects(&rects, &canvases, &resolved, viewport)?;
        let mut paths = rects
            .iter()
            .enumerate()
            .map(|(index, rect)| self.ancestry(rect.object).map(|path| (path, index)))
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();
        for (order, (_, index)) in paths.into_iter().enumerate() {
            rects[index].hierarchy_order = order;
        }
        let mut layout = UiLayout { viewport, rects };
        rules.clip(self, &mut layout)?;
        Ok(layout)
    }

    /// The size and pivot of an object's rectangle, as a script reads them. Every rectangle has
    /// one, including one that is inactive, hidden or under no canvas, which has the size its own
    /// values and any parent rectangle give it. `None` when the object has no `RectTransform`.
    pub fn ui_extent(
        &self,
        viewport: UVec2,
        object: ObjectHandle,
    ) -> Result<Option<RectExtent>, WorldError> {
        Ok(self
            .ui_extent_for_read(viewport, object)?
            .map(|(extent, _)| extent))
    }

    /// Returns the extent and whether validation also depended on a screen-space camera.
    pub fn ui_extent_for_read(
        &self,
        viewport: UVec2,
        object: ObjectHandle,
    ) -> Result<Option<(RectExtent, bool)>, WorldError> {
        Ok(self.resolve_ui_rect(viewport, object)?.map(|r| {
            let extent = RectExtent {
                size: r.placement.size,
                pivot: r.placement.pivot,
            };
            let camera_bound = r.canvas.is_some_and(|(_, canvas)| {
                matches!(canvas.mode, CanvasMode::ScreenSpaceCamera { .. })
            });
            (extent, camera_bound)
        }))
    }

    /// The drawn camera plane transform of a rectangle, independent of its script-visible pose.
    pub fn ui_camera_rect_matrix(
        &self,
        viewport: UVec2,
        object: ObjectHandle,
    ) -> Result<Option<Mat4>, WorldError> {
        Ok(self.resolve_ui_rect(viewport, object)?.and_then(|r| {
            let (_, canvas) = r.canvas?;
            (r.visible && matches!(canvas.mode, CanvasMode::ScreenSpaceCamera { .. }))
                .then_some(r.placement.matrix)
        }))
    }

    fn resolve_ui_rect(
        &self,
        viewport: UVec2,
        object: ObjectHandle,
    ) -> Result<Option<Resolved>, WorldError> {
        check_viewport(viewport)?;
        // A rectangle depends only on its ancestors, so resolving that chain answers the query
        // without laying out every rectangle of the world.
        let chain = self.ancestry(object)?;
        let (rects, mut canvases) = self.ui_parts_of(&chain)?;
        if !rects.contains_key(&object) {
            return Ok(None);
        }
        self.add_camera_canvases(&mut canvases)?;
        let mut parent = None;
        for &node in &chain {
            parent = Some(self.resolve_ui_node(node, parent, &rects, &canvases, viewport)?);
        }
        Ok(parent)
    }

    /// The object and its ancestors, root first.
    pub(super) fn ancestry(&self, object: ObjectHandle) -> Result<Vec<ObjectHandle>, WorldError> {
        // Every rectangle query builds one, so reserve room for a deep interface chain up front
        // instead of growing the vector one parent at a time.
        let mut chain = Vec::with_capacity(ANCESTRY_CAPACITY);
        let mut current = Some(object);
        while let Some(node) = current {
            chain.push(node);
            current = self.parent(node)?;
        }
        chain.reverse();
        Ok(chain)
    }

    /// The rectangles and canvases of `nodes`, keyed by object. An object awaiting destruction
    /// keeps its parts until the frame retires it, as every handle stays usable until then. A
    /// component destroyed on its own no longer counts.
    fn ui_parts_of(&self, nodes: &[ObjectHandle]) -> Result<UiInputs, WorldError> {
        let mut rects = BTreeMap::new();
        let mut canvases = BTreeMap::new();
        for &node in nodes {
            let UiNodeParts { rect, canvas, .. } = self.ui_parts_at(node)?;
            rects.extend(rect.map(|rect| (node, rect)));
            canvases.extend(canvas.map(|canvas| (node, canvas)));
        }
        Ok((rects, canvases))
    }

    pub(super) fn ui_parts_at(&self, node: ObjectHandle) -> Result<UiNodeParts, WorldError> {
        let mut parts = UiNodeParts {
            rect: None,
            canvas: None,
            group: None,
        };
        let node_pending = self.lifetime.objects.contains(&node);
        for &handle in &self.live_object(node)?.components {
            if !node_pending && self.lifetime.components.contains(&handle) {
                continue;
            }
            match self.component(handle)?.desc {
                ComponentDesc::RectTransform(rect) => parts.rect = Some(rect),
                ComponentDesc::Canvas(canvas) => parts.canvas = Some(canvas),
                ComponentDesc::CanvasGroup(group) if group.enabled => parts.group = Some(group),
                _ => {}
            }
        }
        Ok(parts)
    }

    /// Adds the canvases above each camera the given canvases render through, which the camera
    /// check reads. A camera whose ancestry cannot be read is left for that check to report.
    fn add_camera_canvases(
        &self,
        canvases: &mut BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<(), WorldError> {
        let cameras: Vec<_> = canvases
            .values()
            .filter_map(|c| match c.mode {
                CanvasMode::ScreenSpaceCamera { camera, .. } => self.camera_owner(camera).ok(),
                _ => None,
            })
            .collect();
        for camera in cameras {
            if let Ok(chain) = self.ancestry(camera) {
                canvases.extend(self.ui_parts_of(&chain)?.1);
            }
        }
        Ok(())
    }

    fn resolve_ui(&self, viewport: UVec2, rules: &UiLayoutRules) -> Result<UiParts, WorldError> {
        check_viewport(viewport)?;
        #[cfg(test)]
        super::extraction_tests::count(super::extraction_tests::Work::Layout, None);
        let mut rects = BTreeMap::new();
        let mut canvases = BTreeMap::new();
        self.collect_layout_inputs(
            self.component_store().iter(self.identity).map(|(_, c)| {
                #[cfg(test)]
                super::extraction_tests::count(super::extraction_tests::Work::Arena, None);
                c
            }),
            &mut rects,
            &mut canvases,
        );
        self.resolve_layout_inputs(viewport, rules, rects, canvases)
    }

    pub(super) fn layout_partition(
        &self,
        root: ObjectHandle,
        viewport: UVec2,
        nodes: &[ObjectHandle],
        mut parts: Option<&mut super::extraction_cache::RefreshTimes>,
    ) -> Result<UiLayout, WorldError> {
        #[cfg(test)]
        super::extraction_tests::count(super::extraction_tests::Work::Layout, Some(root));
        let mut chain = self.ancestry(root)?;
        chain.pop();
        chain.extend_from_slice(nodes);
        let owned_time = parts.as_deref_mut().map(|p| &mut p.layout_inputs);
        let handles = super::extraction_cache::timed(owned_time, || self.owned_components(&chain));
        let mut rects = BTreeMap::new();
        let mut canvases = BTreeMap::new();
        super::extraction_cache::timed(parts.as_deref_mut().map(|p| &mut p.layout_inputs), || {
            self.collect_layout_inputs(
                handles
                    .into_iter()
                    .filter_map(|handle| self.component_store().get(handle.0)),
                &mut rects,
                &mut canvases,
            )
        });
        let resolved = super::extraction_cache::timed(
            parts.as_deref_mut().map(|p| &mut p.layout_resolve),
            || self.resolve_layout_inputs(viewport, &UiLayoutRules::default(), rects, canvases),
        )?;
        let (mut rects, mut canvases, resolved) = resolved;
        let rects = super::extraction_cache::timed(
            parts.as_deref_mut().map(|p| &mut p.layout_rectangles),
            || {
                self.add_camera_canvases(&mut canvases)?;
                rects.retain(|node, _| resolved[node].root_canvas.is_some());
                self.ui_rects(&rects, &canvases, &resolved, viewport)
            },
        )?;
        let mut rects = rects;
        super::extraction_cache::timed(parts.as_deref_mut().map(|p| &mut p.layout_sort), || {
            let preorder = nodes.iter().copied().zip(0..).collect::<BTreeMap<_, i32>>();
            rects.sort_unstable_by_key(|rect| preorder[&rect.object]);
            for (order, rect) in rects.iter_mut().enumerate() {
                rect.hierarchy_order = order;
            }
        });
        Ok(UiLayout { viewport, rects })
    }

    fn collect_layout_inputs<'a>(
        &self,
        components: impl Iterator<Item = &'a crate::ComponentSnapshot>,
        rects: &mut BTreeMap<ObjectHandle, RectTransform>,
        canvases: &mut BTreeMap<ObjectHandle, Canvas>,
    ) {
        for c in components {
            if self.lifetime.components.contains(&c.handle)
                || self.lifetime.objects.contains(&c.object)
            {
                continue;
            }
            match c.desc {
                ComponentDesc::RectTransform(r) => {
                    rects.insert(c.object, r);
                }
                ComponentDesc::Canvas(ca) => {
                    canvases.insert(c.object, ca);
                }
                _ => {}
            }
        }
    }

    fn resolve_layout_inputs(
        &self,
        viewport: UVec2,
        rules: &UiLayoutRules,
        mut rects: BTreeMap<ObjectHandle, RectTransform>,
        mut canvases: BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<UiParts, WorldError> {
        if canvases.keys().any(|o| !rects.contains_key(o)) {
            return Err(UiError::MissingLayout.into());
        }
        rules.prepare(self, &mut rects)?;
        if !rules.display_scale.is_finite() || rules.display_scale <= 0. {
            return Err(UiError::InvalidCanvas.into());
        }
        for canvas in canvases.values_mut() {
            if canvas.mode != CanvasMode::WorldSpace {
                canvas.scale = super::CanvasScale::Constant(
                    canvas.scale.factor(viewport)? * rules.display_scale,
                );
            }
        }
        let mut projection_canvases = canvases.clone();
        self.add_camera_canvases(&mut projection_canvases)?;
        let mut resolved = BTreeMap::new();
        for object in rects.keys().copied().collect::<Vec<_>>() {
            let mut chain = Vec::new();
            let mut current = Some(object);
            while let Some(node) = current {
                if resolved.contains_key(&node) {
                    break;
                }
                chain.push(node);
                current = self.parent(node)?;
            }
            for node in chain.into_iter().rev() {
                let parent = self.parent(node)?.and_then(|p| resolved.get(&p).copied());
                let value = self.resolve_ui_node_with_cameras(
                    node,
                    parent,
                    &rects,
                    (&canvases, &projection_canvases),
                    viewport,
                )?;
                rules.arrange(self, node, value.placement.size, &mut rects)?;
                resolved.insert(node, value);
            }
        }
        Ok((rects, canvases, resolved))
    }

    fn ui_rects(
        &self,
        rects: &BTreeMap<ObjectHandle, RectTransform>,
        canvases: &BTreeMap<ObjectHandle, Canvas>,
        resolved: &BTreeMap<ObjectHandle, Resolved>,
        viewport: UVec2,
    ) -> Result<Vec<RectLayout>, WorldError> {
        let mut output = Vec::new();
        // Every rectangle under a root canvas is drawn in the root's mode, so they share its camera.
        let mut projections = BTreeMap::new();
        for &object in rects.keys() {
            let r = resolved[&object];
            let Some((canvas, settings)) = r.canvas else {
                continue;
            };
            if !r.visible {
                continue;
            }
            let min = -r.placement.pivot * r.placement.size;
            let max = min + r.placement.size;
            let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)]
                .map(|p| r.placement.matrix.transform_point3(p.extend(0.)));
            if corners.iter().any(|p| !p.is_finite()) {
                return Err(UiError::InvalidRect.into());
            }
            let root = r.root_canvas.unwrap_or(canvas);
            let (pixels_from_world, canvas_camera) = if let Some(&shared) = projections.get(&root) {
                shared
            } else {
                let computed = (
                    self.pixels_from_world(settings.mode, viewport, canvases)?,
                    self.canvas_camera(settings.mode, root, viewport)?,
                );
                projections.insert(root, computed);
                computed
            };
            let screen_corners =
                pixels_from_world.map(|m| corners.map(|p| m.transform_point3(p).truncate()));
            output.push(RectLayout {
                object,
                canvas,
                size: r.placement.size,
                pivot: r.placement.pivot,
                local_to_world: r.placement.matrix,
                corners,
                screen_corners,
                pixels_from_world,
                mode: settings.mode,
                canvas_camera,
                sorting_layer: settings.sorting_layer,
                sorting_order: settings.sorting_order,
                hierarchy_order: 0,
                clip_bounds: None,
            });
        }
        Ok(output)
    }

    fn pixels_from_world(
        &self,
        mode: CanvasMode,
        viewport: UVec2,
        canvases: &BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<Option<Mat4>, WorldError> {
        Ok(match mode {
            CanvasMode::ScreenSpaceOverlay => Some(Mat4::IDENTITY),
            CanvasMode::ScreenSpaceCamera {
                camera,
                orthographic_size,
                ..
            } => {
                #[cfg(test)]
                super::extraction_tests::count(super::extraction_tests::Work::Projection, None);
                let inverse = self.ui_camera(camera, canvases)?.inverse();
                let size = self.camera_plane_size(camera, orthographic_size)?;
                let pixels_per_unit = viewport.as_vec2().y / (2. * size);
                Some(
                    Mat4::from_translation((viewport.as_vec2() * 0.5).extend(0.))
                        * Mat4::from_scale(Vec3::new(pixels_per_unit, pixels_per_unit, 1.))
                        * inverse,
                )
            }
            CanvasMode::WorldSpace => None,
        })
    }

    fn resolve_ui_node(
        &self,
        object: ObjectHandle,
        parent: Option<Resolved>,
        rects: &BTreeMap<ObjectHandle, RectTransform>,
        canvases: &BTreeMap<ObjectHandle, Canvas>,
        viewport: UVec2,
    ) -> Result<Resolved, WorldError> {
        self.resolve_ui_node_with_cameras(object, parent, rects, (canvases, canvases), viewport)
    }

    fn resolve_ui_node_with_cameras(
        &self,
        object: ObjectHandle,
        parent: Option<Resolved>,
        rects: &BTreeMap<ObjectHandle, RectTransform>,
        (canvases, projection_canvases): (
            &BTreeMap<ObjectHandle, Canvas>,
            &BTreeMap<ObjectHandle, Canvas>,
        ),
        viewport: UVec2,
    ) -> Result<Resolved, WorldError> {
        let rect = rects.get(&object);
        let canvas = canvases.get(&object).copied();
        let mut placement = self.ui_placement(object, rect, parent.map(|p| p.placement))?;
        let outer = parent.and_then(|p| p.canvas);
        let mut canvas = canvas;
        let mut visible = self.live_object(object)?.active
            && parent.is_none_or(|p| p.visible)
            && canvas.is_none_or(|c| c.enabled);
        if let Some(c) = canvas.as_mut() {
            if rect.is_none() {
                return Err(UiError::MissingLayout.into());
            }
            if let Some((_, root)) = outer {
                // A canvas inside another canvas is nested: it is laid out as a rectangle of its
                // parent and drawn the way its root canvas is.
                c.mode = root.mode;
                if !c.override_sorting {
                    c.sorting_layer = root.sorting_layer;
                    c.sorting_order = root.sorting_order;
                }
            } else if c.mode != CanvasMode::WorldSpace {
                visible =
                    self.fill_screen(c, &mut placement, visible, viewport, projection_canvases)?;
            }
        }
        // A layout group whose padding exceeds its own size gives its children negative sizes, which
        // scripts read back from the rectangle, so a negative size is kept; only non-finite values fail.
        placement.validate()?;
        Ok(Resolved {
            placement,
            canvas: canvas
                .map(|c| (object, c))
                .or_else(|| parent.and_then(|p| p.canvas)),
            root_canvas: parent
                .and_then(|p| p.root_canvas)
                .or(canvas.map(|_| object)),
            visible,
        })
    }

    /// A screen canvas fills the screen wherever it sits in the hierarchy. Returns whether it is
    /// still visible.
    fn fill_screen(
        &self,
        canvas: &Canvas,
        placement: &mut UiPlacement,
        visible: bool,
        viewport: UVec2,
        projection_canvases: &BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<bool, WorldError> {
        let factor = canvas.scale.factor(viewport)?;
        placement.size = viewport.as_vec2() / factor;
        let visible = visible && self.camera_canvas_visible(canvas.mode)?;
        if visible || canvas.mode == CanvasMode::ScreenSpaceOverlay {
            placement.matrix = self.screen_matrix(
                canvas.mode,
                placement.pivot,
                viewport,
                factor,
                projection_canvases,
            )?;
        }
        Ok(visible)
    }

    pub(super) fn ui_placement(
        &self,
        object: ObjectHandle,
        rect: Option<&RectTransform>,
        parent: Option<UiPlacement>,
    ) -> Result<UiPlacement, WorldError> {
        let parts_epoch = self.ui_epoch();
        let mut local = self.local_transform(object)?;
        let mut size = Vec2::ZERO;
        let pivot = rect.map_or(Vec2::ZERO, |r| r.pivot);
        if let Some(r) = rect {
            size = r.size_delta;
            // Without a rectangle parent there is no anchor space. Keep the native TRS,
            // just as managed Transform does when reading or writing localPosition.
            if let Some(parent) = parent.filter(|p| p.is_rect) {
                let span = r.anchor_max - r.anchor_min;
                size += parent.size * span;
                let anchor = r.anchor_min + span * pivot;
                let xy = r.anchored_position + parent.size * (anchor - parent.pivot);
                local.translation.x = xy.x;
                local.translation.y = xy.y;
            }
        }
        let matrix = parent.map_or(Mat4::IDENTITY, |p| p.matrix) * local.matrix();
        Ok(UiPlacement {
            parts_epoch,
            is_rect: rect.is_some(),
            size,
            pivot,
            matrix,
        })
    }

    /// The local pose of an enabled root camera canvas on the same plane used by UI layout.
    pub fn ui_camera_canvas_pose(
        &self,
        viewport: UVec2,
        object: ObjectHandle,
    ) -> Result<Option<crate::LocalTransform>, WorldError> {
        check_viewport(viewport)?;
        let (rects, mut canvases) = self.ui_parts_of(&[object])?;
        let (Some(rect), Some(canvas)) = (rects.get(&object), canvases.get(&object).copied())
        else {
            return Ok(None);
        };
        let CanvasMode::ScreenSpaceCamera { camera, .. } = canvas.mode else {
            return Ok(None);
        };
        if !self.camera_canvas_visible(canvas.mode)? {
            return Ok(None);
        }
        self.add_camera_canvases(&mut canvases)?;
        let scale = canvas.scale.factor(viewport)?;
        let matrix = self.screen_matrix(canvas.mode, rect.pivot, viewport, scale, &canvases)?;
        let rotation = self.world_rotation(self.camera_owner(camera)?)?;
        Ok(Some(self.local_from_world(
            self.parent(object)?,
            matrix,
            rotation,
        )?))
    }

    fn screen_matrix(
        &self,
        mode: CanvasMode,
        pivot: Vec2,
        viewport: UVec2,
        factor: f32,
        canvases: &BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<Mat4, WorldError> {
        Ok(match mode {
            CanvasMode::ScreenSpaceOverlay => Mat4::from_scale_rotation_translation(
                Vec3::splat(factor),
                glam::Quat::IDENTITY,
                (pivot * viewport.as_vec2()).extend(0.),
            ),
            CanvasMode::ScreenSpaceCamera {
                camera,
                orthographic_size,
                plane_distance,
            } => {
                let size = self.camera_plane_size(camera, orthographic_size)?;
                let unit = camera_plane_unit(size, viewport);
                let xy = (pivot - Vec2::splat(0.5)) * viewport.as_vec2() * unit;
                self.ui_camera(camera, canvases)?
                    * Mat4::from_translation(xy.extend(plane_distance))
                    * Mat4::from_scale(Vec3::splat(unit * factor))
            }
            CanvasMode::WorldSpace => unreachable!(),
        })
    }

    fn canvas_camera(
        &self,
        mode: CanvasMode,
        root: ObjectHandle,
        viewport: UVec2,
    ) -> Result<Option<CanvasCamera>, WorldError> {
        let CanvasMode::ScreenSpaceCamera {
            camera,
            orthographic_size,
            ..
        } = mode
        else {
            return Ok(None);
        };
        self.camera_owner(camera)?;
        let size = self.camera_plane_size(camera, orthographic_size)?;
        Ok(Some(CanvasCamera {
            camera,
            layer: self.object_layer(root)?,
            world_per_pixel: camera_plane_unit(size, viewport),
        }))
    }

    fn camera_plane_size(
        &self,
        camera: ComponentHandle,
        configured_size: f32,
    ) -> Result<f32, WorldError> {
        if configured_size > 0. {
            return Ok(configured_size);
        }
        match self.component(camera)?.desc {
            ComponentDesc::Camera(settings) => Ok(settings.half_height),
            _ => Err(UiError::InvalidCamera.into()),
        }
    }

    pub(super) fn camera_canvas_visible(&self, mode: CanvasMode) -> Result<bool, WorldError> {
        let CanvasMode::ScreenSpaceCamera { camera, .. } = mode else {
            return Ok(true);
        };
        if self.lifetime.components.contains(&camera) {
            return Ok(false);
        }
        let Some(component) = self.component_store().get(camera.0) else {
            return Ok(false);
        };
        let enabled = match component.desc {
            ComponentDesc::Camera(settings) => settings.enabled,
            _ => return Err(UiError::InvalidCamera.into()),
        };
        Ok(enabled && self.active_in_hierarchy(component.object)?)
    }

    fn camera_owner(&self, camera: ComponentHandle) -> Result<ObjectHandle, WorldError> {
        let component = self.component(camera)?;
        if self.lifetime.components.contains(&camera)
            || !matches!(component.desc, ComponentDesc::Camera(_))
        {
            return Err(UiError::InvalidCamera.into());
        }
        Ok(component.object)
    }

    fn ui_camera(
        &self,
        camera: ComponentHandle,
        canvases: &BTreeMap<ObjectHandle, Canvas>,
    ) -> Result<Mat4, WorldError> {
        let owner = self.camera_owner(camera)?;
        let mut current = Some(owner);
        while let Some(node) = current {
            if canvases.contains_key(&node) {
                return Err(UiError::InvalidCamera.into());
            }
            current = self.parent(node)?;
        }
        let matrix = self.world_matrix(owner)?;
        let rigid =
            Mat4::from_rotation_translation(self.world_rotation(owner)?, matrix.w_axis.truncate());
        if !matrix.is_finite() || !matrix.abs_diff_eq(rigid, 1e-4) {
            return Err(UiError::InvalidCamera.into());
        }
        Ok(matrix)
    }
}

/// World units of a camera canvas plane per viewport pixel: the canvas camera's orthographic
/// height over the viewport height.
fn camera_plane_unit(orthographic_size: f32, viewport: UVec2) -> f32 {
    2. * orthographic_size / viewport.as_vec2().y
}
