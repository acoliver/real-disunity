# UI canvas camera identity

`DisunityUiDraw` carries the root screen-space camera canvas's camera component as a world, slot and generation tuple.
An all-zero tuple marks a draw with no camera, including overlay draws and auxiliary records for corner data.
The `canvas_layer` field carries the root canvas GameObject layer (zero when the camera tuple is absent).
The player matches the tuple and layer against the cull of a consumed renderer list in the graphics snapshot.
The atlas draw uses the globals and keywords already in effect at that point. An overlay span
continues to draw at the frame tail.
The managed assembly shares the generated record layout; game scripts continue to bind the camera via the canvas.
