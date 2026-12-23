# Native sprites and UI contributions

`world-simulation::presentation` owns sprite and orthographic camera descriptions, and `world-simulation::tilemap` owns tilemaps: a grid layout (cell size, gap, tile anchor), a palette of tiles and the cells using them. A tile draws at its cell's origin plus the anchor times the cell size, then its own transform. Sprite rectangles are pixels measured from the texture's bottom-left, pivots are normalized, and pixels-per-unit converts the rectangle into native XY metres. Sprite and tile transforms retain the complete object hierarchy matrix, including shear. Bounds remain in native coordinates.

`world-simulation::presentation::extraction::extract_world` produces pathless contributions. Supply texture bytes in `render-plan::simulation::SpriteTextures` (the `simulation` feature) using ordinary `SceneTexture` descriptions, and pass them to `WorldSceneContribution::new` with the plan. Missing referenced textures fail when preparing the scene contribution. Extraction converts native XY geometry and cameras into scene XZ coordinates once. Camera queries and drawing use the same resolved view. The highest enabled active camera depth wins; equal depths retain the first camera. `CameraClear::SolidColor` and `Skybox` clear to the background color with its alpha preserved; `DepthOnly` and `Nothing` return an unsupported-field error, because a frame has one camera.

The built-in `SpriteUnlit` material selects the existing dynamic-quad straight-alpha pipeline. Tint is linear RGBA. Mark authored color textures as sRGB and coverage textures as linear. The shared scene target handles output encoding and 1x or 4x MSAA. Sorting uses ascending layer and order with stable submission ties. Screen overlays follow world quads, then use their own sorting keys.

With `ui`, pass the `extract_ui` output to `append_ui`. Coverage becomes white RGBA with the original alpha, then follows the same material and quad path. Overlay vertices use the selected camera's inverse projection. A layout from a different viewport is rejected; regenerate layout and extraction on resize.

`WorldSceneContribution::new` prepares the texture table and explicit quad corners for either headless scene rendering or the retained host's `RetainedUpdate::World`, which draws the quads with the contribution's view over its clear colour. `SceneGpu::set_dynamic_contribution` replaces textures and geometry together. Rejected uploads retain the old contribution. `clear_dynamic` releases runtime texture, geometry and index-buffer ownership; dropping the resident scene also releases it.

Managed applications create immutable descriptors with `DisunityHost.CreateSprite`. `UnityEngine.SpriteRenderer` reads and writes the native component through generated bindings, including color, sprite, enabled, flips, sorting and world bounds. `Sprite` exposes rect, pivot, pixelsPerUnit and local bounds. Sorting layer IDs are numeric priorities; only the built-in `Default` layer has a supported name. Unsupported names fail explicitly. Sprite cloning retains immutable content and independently clones renderer state.

Mixed hosts call `DisunityHost::export_presentation(viewport, next_texture)` on the same loaded native image. Pass the first unused texture identity above the application's texture table. The engine extracts active sprites, tiles, the selected camera and clear, and Canvas/Text glyphs using that world's own FontBook. Generated bounded copy-outs carry immutable quad observations and linear RGBA coverage. `WorldSceneContribution::new` combines these observations with application texture bytes before ordinary scene preparation. A prepared native frame is replaced by the next extraction and released on world unload. The narrower `export_sprites` API remains available for callers that only need renderer descriptors and matrices.

Call `DisunityHost::export_presentation_from_base` with the last
`PresentationBase` the viewer accepted, or with `None` for a full export. Keep
the base returned with `Same`, `Changed` or `Full` only after the viewer accepts
the corresponding update. If the viewer rejects it, keep the previously
accepted base. The native token is opaque and applies to one world, viewport
and glyph texture floor.

`Same` shares the exact plan allocation and skips quad and coverage copy-out.
`Changed` and `Full` both return a complete plan. `Changed` identifies a
compatible base with intervening feed changes; `Full` is also used when reuse
cannot be verified. Mesh slot extraction checks a separate material epoch.
If either the accepted frame or the current frame uses an interpolated pose,
the native host extracts the world again, even for an empty feed or a UI-only
edit. The first settled frame can serve as the base for the next update.

Play retains mesh views and material slots with the accepted base. `Same`
shares those rows. For `Changed`, `candidate.shares_mesh_views_with(accepted)`
lets Play reuse them when native preparation rebuilt only the UI. A full
extraction requires fresh rows even if the disposition is `Changed` and the
row count is unchanged. Play reads UI and checks mesh and texture generations
every frame. The viewer must accept the update before Play replaces the base
and its rows together.

Retained managed hosts read `DisunityHost::ui_presentation()` after
either export call to observe the same prepared frame. The UI copy-out uses
`DisunityQuad` for pixel corners, image identity, canvas sorting layer and order;
`DisunityUiDraw` carries graphic/text kind, hierarchy preorder and lower-left
pixel clip x/y/width/height. Text draws reference the separate R8 coverage table.
The sequence sorts by layer, order, hierarchy and then kind, with graphics before
text on a shared object. Signed canvas priorities and empty clips are valid;
descending keys and overflowing clip endpoints return an ABI error without
changing the output records.
`PlayerUi` converts the snapshot to the existing `UiOverlay` and retained UI update,
which draws after scene tone mapping. World-space canvas draws remain in the
ordinary scene presentation. See [UI composition](ui.md#text-contract).

Managed Sprite content receives a native immutable identity. Assignment, repeated property reads, sharing between renderers and Instantiate resolve the same managed wrapper while a reference remains alive. Renderer tint and enabled state are independent of that identity. Serialized Color and Bounds fields retain their values, including in arrays and lists. Unsupported serialized types throw NotSupportedException before clone activation.

## Authored camera lists in Play

A cull captures eligible Simple `SpriteRenderer` handles. At snapshot time each
surviving renderer contributes a generated indexed quad in local XY and a
slot-0 `_MainTex` override. The renderer tint travels in vertex colour and
leaves the shared material unchanged. An unassigned slot resolves to one
per-world material with white `_Color` and the native `Sprites/Default` shader
name. A stale explicit slot stays empty. The snapshot publishes the material
and shader through the same tables as other renderer materials.

Play registers the untagged built-in program only for a source-less
`Sprites/Default` shader. It uses the ordinary list filters, passes and shared
depth/stencil attachments. Sprite-Lit, SpriteMask, sliced and tiled draws, and
unsupported packed meshes are outside this authored sprite contract. Stock 2D
presentation continues to use its existing sprite lighting and quad extraction.

## Known limits

Texture replacement uploads each frame, and distinct explicit corners generally prevent draw grouping. The GPU tests check visible replacement and clear; they do not measure resident allocation retirement.
