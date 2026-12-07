# Managed read revisions

`disunity_presentation_revisions_address` still returns the same five-counter prefix.
Success `detail` advertises the extension: the stripe count is in the low 32 bits and
row width in the high 32 bits. A zero detail advertises only the original prefix.
Following the prefix are two shared counters (camera layout and coroutine cancellations),
then one retirement counter per stripe, then the row-major managed revision counters.
The columns are parent, children, flags, script enabled, raw rect, local transform,
camera, canvas, canvas renderer and resolved UI extent. Subtracting the retirement
base from an address returned by `disunity_object_alive`, in 64-bit elements, gives
the row index. Collisions cause a refresh. The storage is read-only and stable while
the library is loaded; read each counter with an atomic acquire load.

`disunity_transform_parent` accepts space 2 to publish a managed sibling reorder.
The supplied parent must be the current parent, or 0 for a root. This operation
publishes the hierarchy change without moving the object, changing native child-set
order or scheduling script callbacks.

`disunity_coroutine_cancelled` uses success detail 1 when more cancellations are ready
for the same world and 0 otherwise. `disunity_ui_rect` uses success detail 1 if the
resolved extent also requires camera-layout validation, and 0 otherwise. Error details
and all signatures retain their existing meanings. The generated ABI revision hash
is unchanged; this managed host requires the advertised table extension at load time.
