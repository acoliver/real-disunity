# Camera component binding on a canvas

`DisunityCanvas.camera_component` names a Camera component in the world's managed component bindings. A screen-space camera canvas normally requires this identity on write. A read returns zero if the binding has retired.

The only exception is a camera-mode write with `camera_component` zero when the existing canvas already refers to a native camera component that is stale and has no managed identity. In that case, the write keeps that exact native component handle. If zero itself has a managed binding, the ordinary resolution path applies. Other camera-mode writes require normal managed binding resolution.

The exception applies only to resolving the camera handle. Every supplied Canvas property is still written and validated normally, including orthographic size, plane distance, shader channels and reference pixels per unit.

In camera mode, `DisunityCanvas.orthographic_size` is a binding choice. Zero follows the named camera's current half-height. A positive finite value fixes the canvas half-height independently. Reads preserve this choice, so writing back unrelated canvas fields keeps the binding. Negative and nonfinite sizes are invalid. The camera's own half-height must always be positive. The [exported draw scale](ui-canvas-camera-scale.md) uses the resolved half-height.

The presentation ABI carries the native camera component identity in `DisunityUiDraw.canvas_camera_world`, `canvas_camera_slot` and `canvas_camera_generation`. `canvas_layer` is the root canvas GameObject's layer index (0–31), including for draws under nested canvases. The host uses the camera identity and root layer to match a renderer-list draw whose culling mask includes that layer. All four fields are zero for draws without a canvas camera.
