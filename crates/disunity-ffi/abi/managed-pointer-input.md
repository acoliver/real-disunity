# Managed pointer input

`disunity_input_pointer_push` inserts desktop move, button, wheel or cancel observations into the world's existing ordered input queue. The button code is left, right or middle. Kind 2 carries line wheel deltas; kind 3 carries pixel wheel deltas. Kind 4 cancels capture and requires zero code and deltas.

`disunity_input_pointer_read` reads the pointer projection for the current fixed or dynamic callback phase. Its state bits are held (bit 0), down (bit 1) and up (bit 2). Position is the last top-left physical client observation, or zero when no position is known. Wheel output contains accumulated line-unit deltas; pixel units remain available in native `PointerState` for future consumers.
