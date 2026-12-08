# Render texture readback visitor

`disunity_render_texture_pixels_take` takes a synchronous visitor and an opaque context.
The call consumes the request and visits the native answer once, after releasing the world lock.
An unanswered or unknown request succeeds without visiting.
A null visitor is rejected without consuming the request.
The visitor receives the context, a borrowed pointer and the count of RGBA floats in bottom-first order.
The pointer is valid only during the visit, and the visitor must not unwind across the ABI.
