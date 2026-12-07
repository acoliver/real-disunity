# Presentation revision counters

`disunity_presentation_revisions_address` writes the address of five contiguous, aligned 64-bit atomic counters in this order: Hierarchy, Activity, Enabled, RectTransform, Transform.
The export does not take a world handle or the session lock.
The address remains valid while the native image is loaded, including across world unloads.
Foreign callers must only read the counters, using atomic acquire loads.

The table invalidates observations; it does not identify changed objects or provide a coherent multi-counter snapshot.
Any world can advance a counter, and creating or destroying a world invalidates the entire table.
Cache entries remain tied to their original world and handles.
Sample the required revisions before filling each entry and reuse the result only while the relevant revisions match.
