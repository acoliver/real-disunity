# Ordered camera UI draw requests

`disunity_offscreen_draw_camera_ui(world, camera, subset)` records the consumption of a camera UI renderer list. It validates the camera and carries its full component key and the signed subset mask. Creation of the managed list does not record work. Execution of `CommandBuffer.DrawRendererList` records the draw request in the same stream as target changes, regular lists and global writes.

The graphics snapshot wire version is 24. Work tag 24 carries the camera component key followed by the signed 32-bit subset. The position and current target are given by the containing stream; the request does not change the target.
