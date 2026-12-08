using Disunity.Native;

namespace UnityEngine;

/// <summary>The calls that read pixels of a render texture back: one records the request in the offscreen list, the host's flush
/// answers it, and the other takes the answer.</summary>
internal static unsafe partial class WorldGraphics
{
    /// <summary>Records a read of a rectangle of mip 0 of a render texture and returns the id of the request.</summary>
    internal static ulong RecordReadPixels(ulong texture, uint x, uint y, uint width, uint height)
    {
        ulong request;
        Check(NativeBindings.disunity_render_texture_read_pixels(World, texture, x, y, width, height, &request));
        return request;
    }

    /// <summary>Visits a native readback answer for the duration of the call, if one exists.</summary>
    internal static void TakePixels(ulong request, delegate* unmanaged[Cdecl]<void*, float*, uint, void> visit, void* context) =>
        Check(NativeBindings.disunity_render_texture_pixels_take(World, request, visit, context));
}
