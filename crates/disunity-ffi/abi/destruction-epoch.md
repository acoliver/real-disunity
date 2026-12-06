# Destruction epoch

`disunity_destruction_epoch_address` writes the address of an aligned 64-bit atomic
counter shared by all worlds in the loaded native image. The address remains valid
until the image unloads. Borrowers must read with an atomic acquire load and must
never write or free the counter. A null output pointer returns `INVALID_ARGUMENT`.

Object and component storage retirements and world removal advance the counter.
Pending `Destroy` requests leave the counter unchanged until retirement. A caller
can sample the epoch before validating an object handle and reuse a live answer
while the epoch remains unchanged. The epoch provides invalidation; the world and
full handle still determine identity and where to validate it.
