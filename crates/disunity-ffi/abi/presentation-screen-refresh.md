`disunity_presentation_screen(world, width, height, glyph_floor, output)` refreshes
only the UI, the lights, the render-shadows switch and the presented camera
header for a caller that already shows the game screen. It reuses the world's
stored prepared plan, retargeting its camera to the refresh size, and stores
the refreshed UI, lights and shadow switch where the usual presentation reads
look. It does not extract quads, coverage, mesh objects or a world picture,
and fails when no full extraction has stored a world picture to compose the
UI over. The caller writes the camera header into `output`, as
`disunity_presentation_prepare` does.
