`disunity_presentation_screen(world, width, height, glyph_floor, output)` lets
`DisunityHost::refresh_presentation_screen` update the UI, lights, shadow
switch and camera while the retained driver shows the game's own screen.
It retargets the stored world plan's camera to the requested size and
composes the UI over that plan. It fails if no full extraction has stored
a world plan.

The caller supplies writable storage for one `DisunityPresentation`.
On success, `disunity_presentation_screen` writes the camera header to
`output`. The host reads `present` to decide whether to return a camera.
The generated managed import uses the same output pointer contract.
