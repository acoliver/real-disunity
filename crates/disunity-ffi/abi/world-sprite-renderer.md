# SpriteRenderer in authored camera lists

`DisunitySprite` appends the world material ID (0 for no explicit slot), rendering-layer mask,
Simple/Sliced/Tiled draw mode (0/1/2), and a force-rendering-off boolean. Writes validate a newly
assigned material against the world. A destroyed material leaves an empty slot at capture.

The content fields append `placement` (0: full rect, 1: rectangular atlas trim, 2: unsupported
for authored geometry), the original pixel size and the trim offset. The sizes and offsets apply
only to tag 1. `disunity_sprite_register`, `disunity_sprite_validate`, `disunity_sprite_read`,
`disunity_sprite_write`, tilemap input and `disunity_world_export_sprites` all use the expanded
record. The texture rect and stock lighting retain their existing meanings. The export manifest's
function list and signatures are unchanged; the generated ABI surface records the new layout.

Graphics snapshot version 29 uses renderer mesh tag 1 for indexed generated geometry with
gamma-encoded colours and tag 2 for indexed generated geometry with linear colours. Each carries
the component handle, sort origin, tint, vertex and index counts, vertices and indices. The sprite
texture is carried by the existing slot-0 property block.
