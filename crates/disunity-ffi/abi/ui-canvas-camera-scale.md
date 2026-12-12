# UI canvas camera plane scale

`DisunityUiDraw::canvas_world_per_pixel` is the size in world units of one viewport pixel on the plane of the
root screen-space camera canvas: `2 * orthographic size / viewport height`. It is zero when the camera tuple is
absent, and a positive finite number when the tuple is present.
The player draws the pixel-mapped vertices of a camera canvas run with an object-to-world scale of that size and a
projection that gives one world unit that many pixels, the inputs the canvas camera gives a game shader, so a
shader that combines the world scale the game's own code read from the canvas root with the pixels per world unit
of the projection gets the same result as it does under the camera. The record grows from 288 to 296 bytes.
