# Committed text input

Four exports carry window text into the world's ordered input queue and read it back for the current fixed or dynamic callback phase.

`disunity_input_text_push` queues one text observation without a cursor. Kind 0 enables text input, 1 is an IME preedit, 2 commits text, 3 cancels the preedit and 4 disables text input. Text is UTF-8. Only a preedit or a commit carries text; the other kinds require a zero length. A null pointer with a non-zero length, invalid UTF-8, an unknown kind, or text on a kind that carries none is an invalid argument. The world refuses a commit or preedit over 65,536 bytes and drops text while the window is unfocused, as for keys.

`disunity_input_preedit_push` queues a preedit with an optional cursor: null, or two u32 values giving the start and end UTF-8 byte offsets. The world refuses a cursor that does not fall on character boundaries.

`disunity_input_text_read` returns the phase's committed text: every commit of the frame, joined in order. `disunity_input_preedit_read` returns the last preedit of the frame that no later commit, cancel or disable replaced. Both copy whole strings only: when `capacity` is smaller than the text they write nothing, store the required byte count in `written` and return BUDGET, so a capacity probe with a null output and zero capacity reports the length. A phase other than 0 (dynamic) or 1 (fixed) is an invalid argument.

The host pushes text from the window's committed text and IME events. Managed `Input.inputString` reads the committed text and `Input.compositionString` reads the preedit, once per frame.
