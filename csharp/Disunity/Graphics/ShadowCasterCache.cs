using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine.Rendering;

/// <summary>
/// The shadow casters of the world, each renderer as its world box, shadow casting mode and layer, gathered once and shared by
/// every <see cref="ScriptableRenderContext.Cull"/> that asks until the world changes. Camera.Render can nest during an update,
/// so the frame number shares one gather across those pipeline runs; managed scene edits invalidate it immediately. A frame
/// advance, renderer addition or destruction also changes its stamp, and unloading the world drops it.
/// </summary>
internal static class ShadowCasterCache
{
    private readonly record struct Stamp(ulong World, uint Frame, int Renderers, int Destructions);

    private static Stamp _stamp;
    private static DisunityShadowCaster[]? _casters;

    /// <summary>How many times the renderers were gathered; tests read it.</summary>
    internal static int Gathers { get; private set; }

    /// <summary>The casters of the world as of this frame, gathered if no shared gather is current.</summary>
    public static DisunityShadowCaster[] Get()
    {
        var stamp = new Stamp(DisunityHost.WorldHandle, Time.Frame, DisunityHost.NativeComponentVersion<Renderer>(),
            DisunityHost.ImmediateDestructions);
        if (_casters is null || stamp != _stamp)
        {
            _casters = Gather();
            _stamp = stamp;
        }
        return _casters;
    }

    /// <summary>Forgets the gathered casters; the next shadow query gathers again.</summary>
    public static void Invalidate() => _casters = null;

    /// <summary>
    /// Invalidates only when a change can affect a renderer's gathered caster record. With nothing gathered there is nothing
    /// to drop, so the subtree is not searched: a frame that moves many objects searches at most until its first invalidation.
    /// </summary>
    internal static void InvalidateForRendererSubtree(GameObject root)
    {
        if (_casters is not null && root.GetComponentInChildren<Renderer>(true) is not null) Invalidate();
    }

    private static DisunityShadowCaster[] Gather()
    {
        Gathers++;
        var found = new List<DisunityShadowCaster>();
        foreach (var renderer in DisunityHost.NativeComponentsOf<Renderer>())
        {
            if (!renderer || !renderer.enabled || !renderer.gameObject.activeInHierarchy) continue;
            var bounds = renderer.bounds;
            if (bounds.size == Vector3.zero) continue;
            found.Add(new DisunityShadowCaster
            {
                min_x = bounds.min.x, min_y = bounds.min.y, min_z = bounds.min.z,
                max_x = bounds.max.x, max_y = bounds.max.y, max_z = bounds.max.z,
                casting_mode = (uint)renderer.shadowCastingMode,
                layer = (uint)renderer.gameObject.layer,
            });
        }
        return found.ToArray();
    }
}
