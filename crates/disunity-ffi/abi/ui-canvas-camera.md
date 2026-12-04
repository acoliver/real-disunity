# UI canvas camera identity

`DisunityUiDraw` carries the root screen-space camera canvas's camera component as a world, slot and generation tuple.
An all-zero tuple marks a draw with no camera, including overlay draws and auxiliary records for corner data.
The native player matches the tuple against camera work in the graphics snapshot to select the draw's shader globals.
The managed assembly shares the generated record layout; game scripts continue to bind the camera via the canvas.
