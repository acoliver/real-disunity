# Object retirement stripes

`disunity_object_alive` writes the address of the object's retirement stripe and its sampled epoch, or a null address for a stale object.
The lookup and sample are taken under the same store lock.
This replaces the scalar alive flag and the `disunity_destruction_epoch_address` export.

A wrapper can validate a positive answer by acquire-loading the aligned 64-bit value at that read-only address while the native image is loaded.
Object retirement advances the stripe for that slot; a collision causes a fresh lookup and cannot revive a stale handle.
Component retirement does not change an object's stripe.
World destruction invalidates all stripes, and managed wrappers reject handles from a different world before consulting the cache.
