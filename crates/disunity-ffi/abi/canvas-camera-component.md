# Camera component binding on a canvas

`DisunityCanvas.camera_component` names a Camera component in the world's managed component bindings.
A screen-space camera canvas requires this identity on write. A read returns zero if the binding has retired.
`DisunityUiDraw.canvas_camera_world`, `canvas_camera_slot` and `canvas_camera_generation` identify the camera component. The graphics snapshot preserves these fields so the host can match the canvas draw to that camera's renderer-list draw placement.
