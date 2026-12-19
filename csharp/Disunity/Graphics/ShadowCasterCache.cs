using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine.Rendering;

/// <summary>
/// The shadow casters of the world, each renderer as its world box, shadow casting mode and layer, gathered once and shared by
/// every <see cref="ScriptableRenderContext.Cull"/> that asks until the world changes. Camera.Render can nest during an update,
/// so the frame number shares one gather across those pipeline runs; managed scene edits invalidate it immediately. A frame
/// advance checks the native dirty set. Renderer roster changes replace its sources; unloading drops it.
/// </summary>
internal static class ShadowCasterCache
{
    private readonly record struct Stamp(ulong World, uint Frame, int Renderers, int Filters, int Destructions);

    private readonly record struct RosterStamp(ulong World, int Renderers, int Filters, int Destructions);

    private static Stamp _stamp;
    private static RosterStamp _rosterStamp;
    private static bool _hasRoster;
    // The native gather writes into this buffer and leaves it untouched when nothing changed, so the first _count records are
    // always the last complete result. Readers use them only while they ask, so no copy is handed out.
    private static DisunityShadowCaster[] _buffer = [];
    private static int _count;
    private static bool _current;

    /// <summary>How many times the renderers were gathered; tests read it.</summary>
    internal static int Gathers { get; private set; }

    /// <summary>How many gathers received new records from the native gather; tests read it.</summary>
    internal static int Writes { get; private set; }

    /// <summary>The casters of the world as of this frame, gathered if no shared gather is current. The records stay valid
    /// until the next call.</summary>
    public static ReadOnlySpan<DisunityShadowCaster> Get()
    {
        var stamp = new Stamp(DisunityHost.WorldHandle, Time.Frame, DisunityHost.NativeComponentVersion<Renderer>(),
            DisunityHost.NativeComponentVersion<MeshFilter>(), DisunityHost.ImmediateDestructions);
        if (!_current || stamp != _stamp)
        {
            Gather(new(stamp.World, stamp.Renderers, stamp.Filters, stamp.Destructions));
            _stamp = stamp;
            _current = true;
        }
        return _buffer.AsSpan(0, _count);
    }

    /// <summary>Forgets the gathered casters; the next shadow query gathers again.</summary>
    public static void Invalidate() => _current = false;

    /// <summary>
    /// Invalidates only when a change can affect a renderer's gathered caster record. With nothing gathered there is nothing
    /// to drop, so the subtree is not searched: a frame that moves many objects searches at most until its first invalidation.
    /// </summary>
    internal static void InvalidateForRendererSubtree(GameObject root)
    {
        if (_current && root.GetComponentInChildren<Renderer>(true) is not null) Invalidate();
    }

#if DEBUG
    [ThreadStatic] internal static Action? OnGatherNativeCall;
#endif

    internal static void InvalidateSources()
    {
        _hasRoster = false;
        Invalidate();
    }

    internal static void Reset()
    {
        InvalidateSources();
        _buffer = [];
        _count = 0;
    }

    private static unsafe void Gather(RosterStamp stamp)
    {
        Gathers++;
        DisunityShadowSource[]? replacement = null;
        if (!_hasRoster || _rosterStamp != stamp)
        {
            replacement = DisunityHost.ShadowSources();
            // At most one output per roster entry. Reserve the upper bound in one crossing.
            if (_buffer.Length < replacement.Length) Array.Resize(ref _buffer, replacement.Length);
        }
        uint written;
        fixed (DisunityShadowSource* sources = replacement)
        fixed (DisunityShadowCaster* output = _buffer)
        {
#if DEBUG
            OnGatherNativeCall?.Invoke();
#endif
            var count = replacement is null ? uint.MaxValue : (uint)replacement.Length;
            DisunityHost.ThrowIfError(NativeBindings.disunity_shadow_casters(stamp.World, sources, count,
                output, (uint)_buffer.Length, &written));
        }
        _hasRoster = true;
        _rosterStamp = stamp;
        if (written == uint.MaxValue) return;
        _count = (int)written;
        Writes++;
    }
}
