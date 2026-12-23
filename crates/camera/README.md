# CPU resolved camera

`CameraState` and `resolve(&CameraState) -> Result<ResolvedView, ViewError>` provide the shared CPU camera boundary. The crate has no GPU or window dependency. Controllers retain their input, movement, zoom and profile policies.

## Inputs and coordinate ownership

- `CameraPose` supplies an eye in metres and explicit forward/up directions. Resolution normalizes the directions and orthogonalizes the view basis. A planar view needs an up direction independent of forward.
- `CameraLens::Perspective` takes vertical field of view in radians and finite `0 < near < far` distances in metres.
- `CameraLens::Orthographic` takes a finite positive vertical half-height and finite `0 <= near < far`. Horizontal half-width follows viewport aspect.
- `Viewport` is the camera-profile viewport type. Zero dimensions are errors. Resize updates the state and resolves a new immutable view.
- `ViewConvention` selects right-handed or DirectX left-handed raster conventions.

The resolver does not reinterpret world axes or convert source units. All geometry, camera poses and query points must use the same coordinate frame. Governed scene documents remain Z-up millimetres. `SceneView` converts their integral camera positions to metres. FreeFly and RTS controllers use Y-up controller coordinates. Any adapter between a Y-up source and the Z-up scene must make its world-frame conversion explicit at its boundary.

## Outputs and reconstruction coupling

Matrices multiply glam column vectors. Depth is non-reversed zero-to-one: near maps to zero and far maps to one.

| Accessor | Contract |
| --- | --- |
| `view_matrix` | World to the selected raster view space. Right-handed forward is -Z; DirectX-left-handed forward is +Z. |
| `projection_matrix` | Raster view to homogeneous clip space. |
| `view_projection_matrix` | Single-precision world to clip, used by forward projection and point-frustum tests. |
| `inverse_view_projection_matrix` | Inverse of the actual single-precision raster VP. |
| `reconstruction_view_matrix` | Right-handed world-to-view affine matrix for either raster convention. |
| `reconstruction_projection_matrix` | Projection paired with that right-handed reconstruction view. The left-handed raster convention mirrors clip X. |
| `eye_meters`, `viewport`, `convention`, `depth_convention` | The camera's world-space eye and resolved presentation metadata. |

Use both reconstruction matrices from the same `ResolvedView`. Combining a left-handed raster projection with its right-handed reconstruction view gives incorrect depth. `ViewHandedness::reconstruction_projection` builds the reconstruction projection from a right-handed projection; `ResolvedView` uses it, and callers holding their own matrices can use it directly.

Camera construction uses f64 inputs and intermediate view/projection arithmetic, followed by f32 GPU matrices. VP is narrowed after multiplication; multiplying its separately narrowed view/projection matrices can differ by floating-point rounding.
Inverse screen queries use a separate f64 inverse. Resolution inverts the f64 VP; `with_raster_sample` rebuilds the query inverse from the widened, shifted raster VP and uses the output viewport for screen queries.
Resolution rejects nonfinite matrices, singular inverses and clip volumes whose near/far corners become infinite at GPU precision.

## Screen queries

`world_to_screen` returns continuous top-left pixel coordinates and raster depth. Coordinates describe pixel edges; the centre of pixel `(x, y)` is `(x + 0.5, y + 0.5)`. Projection permits finite points outside the viewport/frustum and reports homogeneous or pixel-coordinate overflow. It does not establish visibility or occlusion.

`screen_to_world` accepts finite continuous coordinates, including positions outside the viewport, with depth in `0..=1`. It converts pixels to normalized device coordinates in f64 using the exact integer viewport dimensions, applies the f64 query inverse, and returns f32 world coordinates. Nonfinite inputs or out-of-range depth return `InvalidScreenPoint`. A zero homogeneous divisor or nonfinite f32 world coordinates return `PointAtInfinity`. `contains_point` tests the six homogeneous clip planes.

`screen_ray` returns an f32 near-plane origin and a unit direction for either lens. It computes the direction in f64 from the homogeneous inverse before rounding to f32, so finite endpoints that round to the same point can still define a ray. The direction follows far minus near, including offscreen pixels whose endpoints have opposite homogeneous divisor signs. Nonfinite pixels return `InvalidScreenPoint`. Both endpoints must pass the same checks as `screen_to_world`; an undefined direction also returns `PointAtInfinity`.

`ScreenRay::intersect_plane` uses f64 intermediates so finite nonzero f32 plane-normal scales do not overflow or underflow during normalization. It rejects parallel rays, nonfinite geometry and intersections behind the ray origin.

## Segment queries

`Segment::new(start, end)` takes two finite points in one world frame and returns `ViewError::InvalidWorldPoint` otherwise. A segment is finite: shapes beyond its end point are not hit, unlike `ScreenRay`. Each query returns the first point where the segment enters the shape, with `t` in `0..=1` along it.

| Query | Contract |
| --- | --- |
| `intersect_sphere(center, radius)` | Solid sphere; surface contact counts. A start point inside gives `t = 0`. |
| `intersect_aabb(min, max)` | Solid axis-aligned box (slab method); faces, edges and corners count. A start point inside gives `t = 0`. |
| `intersect_triangle(a, b, c)` | Two-sided Moller-Trumbore; edges and corners count. Returns a `TriangleHit` with the winding normal `(b - a) x (c - a)` (vertices `a`, `b`, `c`) and a `front_face` flag, true when the segment travels against that normal. Parallel segments, including coplanar ones, and zero-area triangles do not hit. |
| `closest_distance_to_point(point)` | Distance to the nearest point of the segment, ends included; suits conservative rejects. |

A zero-length segment is a point: it hits a sphere or box when inside or on it (`t = 0`) and never hits a triangle. Shapes with non-finite coordinates, a negative radius or an inverted box are empty and return `None`.

## Integer triangle and box contact

`worldrunner::scene::camera::triangle_touches_box(triangle, min, max)` tests one triangle against a closed axis-aligned box.
Supply three vertices and both box corners as `[i32; 3]` points in the same coordinate frame and units.
The test is exact across the full `i32` range and accepts either winding.

A box that touches the triangle at a single point counts, as does a box that cuts through the triangle’s interior without reaching any of its edges.
Collinear vertices define a segment, and three identical vertices define a point.
Equal bounds on any axis are valid, including `min == max` for a point box.
If `min` exceeds `max` on any axis, the box is empty and the query returns `false`.

## Controller adapters

`FreeFlyCamera::camera_view` and `RtsCamera::camera_view` apply aspect, clip and FOV normalization and return a `CameraView` built by the common resolver. A non-finite near becomes 0.01 m and a finite near is raised to at least 0.01 m. Inputs that cannot describe a finite invertible camera produce a NaN VP through this non-`Result` interface; `resolved_view(viewport, near, far)` returns the resolution error instead.

`SceneView` stores one `ResolvedView`; `resolved_view()` borrows it, and `from_resolved` adapts a previously resolved camera without recalculation. `ViewError::Resolution` carries shared resolution diagnostics alongside the direction, roll, viewport and orthographic variants.

The Orbit controller delegates to `SceneView::new`, so its views use the same resolver.

## Integration and tests

`SceneView` and camera controllers share matrix resolution, inverse, reconstruction, viewport and screen-query contracts. `SceneView` converts its f32 unit/angle inputs before resolution.

Headless [landmark tests](../worldrunner/tests/resolved_camera.rs) compare rendered pixels with CPU screen queries for perspective and orthographic lenses, both handedness conventions, and resized viewports.

The facade exposes this contract through `worldrunner::scene::camera` with `default-features = false, features = ["scene"]`. The `gfx` feature also exposes it as `gfx::worldrunner_camera`. The [facade consumer tests](../worldrunner/tests/resolved_camera.rs) execute shared planar queries, FreeFly/RTS reconstruction, and governed SceneView construction with scene-only features. Enabling `scene-viewer` additionally exercises Orbit drag, zoom, resize, inverse queries and ray intersection through the same facade.

The resolver owns camera mathematics. Window lifecycle and capture scheduling belong to the host (`scene-viewer`) and renderer (`render-scene`).
