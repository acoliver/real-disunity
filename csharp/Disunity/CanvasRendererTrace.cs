using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public sealed partial class CanvasRenderer
{
    /// <summary>One line of what this renderer submits and what the draw depends on: colour, alpha, inherited alpha, cull,
    /// clip, material shader, texture identity and vertex count. Used by <see cref="UiObjectTrace"/>.</summary>
    internal unsafe string TraceState()
    {
        var state = Read();
        var info = new DisunityUiGraphicInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_geometry_read(DisunityHost.WorldHandle, Handle, &info, null, 0));
        var clip = state.has_rect_clipping == 1
            ? FormattableString.Invariant($"on ({state.clip_x}, {state.clip_y}, {state.clip_width}, {state.clip_height})")
            : "off";
        var shader = GetMaterial(0) is { } material && material ? material.shader.name : "none";
        return FormattableString.Invariant(
            $"color=({state.r}, {state.g}, {state.b}, {state.a}) alpha={state.alpha} inheritedAlpha={GetInheritedAlpha()} cull={state.cull == 1} clip={clip} shader={shader} texture={info.texture}/kind{info.texture_kind} vertices={info.vertex_count}");
    }
}
