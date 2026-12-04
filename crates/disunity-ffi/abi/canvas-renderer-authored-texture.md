# CanvasRenderer authored texture override

`disunity_canvas_renderer_texture_write` appends `authored_identity: u64` and
`authored_kind: u32` to the existing screen texture pair. Both pairs are validated
before either changes. For each pair, kind 0 names a stored player texture (0 for
none), and kind 1 names a live world render texture. The screen pair retains its
fallback and suppression rules. The authored pair carries the explicit renderer
texture and supplies a per-draw `_MainTex` override for world-space geometry. An
absent override lets the draw read the live material. The graphics snapshot
carries the override in its existing renderer property block; its encoding is unchanged.
