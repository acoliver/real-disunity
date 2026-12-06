# Shadow caster batch

`disunity_shadow_casters` visits the caller's renderer roster in order under one world lock and writes at most one record per entry.
The roster supplies managed component identity and order, the visible mesh filter, the skinned mesh and its optional local override, and the sprite shadow mode.
The world reads live renderer settings, hierarchy activity, transforms and layer; stale, disabled, inactive and empty renderers are skipped.
Shadow-off renderers remain in the batch for the later light query to filter.
`DisunityShadowCaster.renderer` identifies the source renderer; `disunity_shadow_query` uses its geometry and settings only.

Zero output capacity probes the count.
A short output buffer receives a prefix and the required count.
A buffer sized to the input roster needs only one call, even if it has just grown.
`disunity_shadow_mesh_bounds_write` supplies center and extents when a managed mesh is assigned or edited, independently of its triangle data uploads.
