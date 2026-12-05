# Camera component binding on a canvas

`DisunityCanvas.camera_component` names a Camera component in the world's managed component bindings.
A screen-space camera canvas requires this identity on write. A read returns zero if the binding has retired.
The presentation ABI carries the native camera component identity in `DisunityUiDraw.canvas_camera_world`, `canvas_camera_slot` and `canvas_camera_generation`. `canvas_layer` is the root canvas GameObject's layer index (0–31), including for draws under nested canvases. The host uses the camera identity and root layer to match a renderer-list draw whose culling mask includes that layer. All four fields are zero for draws without a canvas camera.
