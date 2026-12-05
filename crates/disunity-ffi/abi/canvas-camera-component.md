# Camera component binding on a canvas

`DisunityCanvas.camera_component` names a Camera component in the world's managed component bindings.
A screen-space camera canvas requires this identity on write. A read returns zero if the binding has retired.
`DisunityUiDraw` and the graphics snapshot continue to carry the native component key for matching the canvas draw to the camera's ordered UGUI request.
