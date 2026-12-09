# Watched rectangle sizes

`disunity_ui_watch_rect_size` registers an owner when its first managed dimension listener
joins and removes the watch when its last listener leaves. Releasing an already retired
owner is harmless. An owner need not have a rectangle at registration time.

`disunity_ui_take_rect_size_changes` with null output and zero capacity takes one snapshot
and returns the record count in `written`. If it is nonzero, call again with a writable
array of that many `DisunityRectSizeChange` records. A short buffer returns code 2 and
keeps the snapshot available. A successful copy consumes the snapshot. Changes made
between sizing and copying belong to the following snapshot. Zero records require no copy.

Records carry the owner identity and final width and height, in unspecified order.
Eligibility changes can also publish a size so a listener can catch up after being inactive.
The managed host keeps the listener registration order and runs both canvas flushes.
