# Batch draw layer and renderer list

`DisunityDrawBatch` carries the ordinary layer from the callback's draw range and the ID of its frame-local renderer list (`0` for an explicit batch draw). The layer must be from 0 to 31, and a nonzero list ID must name a list created in the same frame. The [graphics snapshot](graphics-snapshot-sections.md) carries these values in `BLYR` and `BLST`, with the split visibility mask in `BSPL` and flags in `BFLG`. The host applies the list and camera layer masks before planning the draw.
