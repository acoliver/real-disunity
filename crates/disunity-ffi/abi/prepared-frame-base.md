# Prepared frame base

`disunity_presentation_prepare_from_base` takes a revision-1 request containing
the viewport, glyph floor and a previously returned token. A zero token requests
a full frame. The token is opaque and belongs to one loaded world and one
viewport and glyph-floor pair. A successful prepare that replaces the frame,
including the legacy full prepare, supersedes the previous token.

On success the request reports one of three dispositions:

- **Full (0):** the native side could not use the supplied base. It prepares a complete frame and returns a new nonzero token.
- **Same (1):** the supplied base still describes the frame. The native side returns the stored header and the same token without extracting the frame again.
- **Changed (2):** the supplied base matched a retained observation with intervening changes. The native side prepares a complete frame and returns a new nonzero token.

Callers use the existing presentation exports to read the prepared rows. These
reads preserve the token. Retain the returned token together with the frame it
describes only once the consumer has accepted that frame.

A frame is reusable (Same, or a UI-only rebuild for changes the world feed labels
as UI) while the world feed holds no other row since the frame, no script
callback is in flight or was in flight when the frame was taken, no body
interpolates, and the inputs the feed does not record are unchanged (mesh slot
material contents). ABI writes do not invalidate a frame by themselves; a write
that changes the picture does so through the world feed. A failed scheduling call
discards the stored frame.
