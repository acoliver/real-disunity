# Canvas render order

`disunity_canvas_render_order` returns the canvas's root rank in native painter
order, starting at zero. A canvas outside the active draw order reports -1.
Managed `Canvas.renderOrder` uses this for comparing hits between roots;
`CanvasRenderer.absoluteDepth` gives hierarchy order within a root.
