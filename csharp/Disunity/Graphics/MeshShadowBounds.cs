using Disunity.Hosting;
using Disunity.Native;
using UnityEngine.Rendering;

namespace UnityEngine;

public partial class Mesh
{
    private ulong _shadowBoundsWorld;
    internal ulong ShadowMeshId => unchecked((uint)GetInstanceID());

    internal void PublishShadowBounds()
    {
        if (_shadowBoundsWorld != DisunityHost.WorldHandle) WriteShadowBounds();
    }

    private void SetBounds(Bounds value)
    {
        if (_bounds.Equals(value)) return;
        _bounds = value;
        if (_shadowBoundsWorld != 0 && _shadowBoundsWorld == DisunityHost.WorldHandle) WriteShadowBounds();
        ShadowCasterCache.Invalidate();
    }

    private unsafe void WriteShadowBounds()
    {
        var world = DisunityHost.WorldHandle;
        var center = _bounds.center;
        var extents = _bounds.extents;
        float* data = stackalloc float[] { center.x, center.y, center.z, extents.x, extents.y, extents.z };
        DisunityHost.ThrowIfError(NativeBindings.disunity_shadow_mesh_bounds_write(world, ShadowMeshId, data));
        _shadowBoundsWorld = world;
    }
}
