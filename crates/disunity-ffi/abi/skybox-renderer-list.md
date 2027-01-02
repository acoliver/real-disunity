# Sky draw

`disunity_offscreen_draw_skybox` records a draw of the sky at the current position in the world offscreen command stream. `mesh` is the mesh around the camera and `material` is the sky material, whose every pass is drawn. The host centres the mesh on the camera and places it at the far plane, so nearer geometry stays in front of it.

`view` and `projection` are 16 floats each, column-major, and apply to this draw alone. A null pointer leaves the value that the last camera setup or view and projection record set. Work recorded after the sky keeps its own view and projection.

The managed side records it when a command buffer draws a list made by `ScriptableRenderContext.CreateSkyboxRendererList`. A list with no sky material records nothing.
