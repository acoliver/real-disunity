using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

internal enum PresentationReadRevision
{
    Parent, Children, Flags, Enabled, Rect, Transform, Camera, Canvas, CanvasRenderer, Extent, Size,
    Count
}

internal readonly record struct PresentationStamp(ulong Local, ulong Shared, ulong HierarchyActivity, ulong CameraLayout = 0);
internal readonly record struct RectListenerRevisions(ulong Extent, ulong Activity, ulong Enabled);
internal readonly record struct RectNotificationEpoch(
    ulong Hierarchy, ulong Activity, ulong Enabled, ulong Layout, ulong Transform, ulong CameraLayout, ulong Viewport);

// One typed entry on its owning wrapper. Store the stamp sampled before entering native code.
internal struct PresentationCache<T>
{
    private bool _filled;
    private PresentationStamp _stamp;
    private T _value;
    private ulong _context;

    internal bool TryRead(PresentationStamp stamp, out T value, ulong context = 0)
    {
        value = _value;
        return _filled && _stamp == stamp && _context == context;
    }

    internal T Store(PresentationStamp stamp, T value, ulong context = 0)
    {
        _value = value;
        _stamp = stamp;
        _context = context;
        _filled = true;
        return value;
    }
}

internal static unsafe class PresentationReadCache
{
    private const int SharedOffset = 5;
    private const int RetirementOffset = 7;
    private static ulong* _address;
    private static ulong* _rows;

    internal static void Initialize()
    {
        if (_address != null) return;
        ulong* address;
        var result = NativeBindings.disunity_presentation_revisions_address(&address);
        DisunityHost.ThrowIfError(result);
        if (address == null || result.detail >> 32 != (ulong)PresentationReadRevision.Count || (uint)result.detail == 0)
            throw new InvalidOperationException("native library does not expose the managed presentation revision table");
        _rows = address + RetirementOffset + (uint)result.detail;
        _address = address;
    }

    internal static ulong CameraLayoutRevision => Volatile.Read(ref _address[SharedOffset]);

    /// <summary>World counts of parent changes, activation changes and enabled changes.</summary>
    internal static (ulong Hierarchy, ulong Activity, ulong Enabled) Membership =>
        (Volatile.Read(ref _address[0]), Volatile.Read(ref _address[1]), Volatile.Read(ref _address[2]));
    internal static ulong CancellationRevision => Volatile.Read(ref _address[SharedOffset + 1]);

    internal static RectNotificationEpoch RectNotifications => new(
        Volatile.Read(ref _address[0]), Volatile.Read(ref _address[1]), Volatile.Read(ref _address[2]),
        Volatile.Read(ref _address[3]), Volatile.Read(ref _address[4]), CameraLayoutRevision, DisunityHost.ViewportKey);

    // Painter depth depends on native hierarchy order, canvas/rectangle presence, and this
    // owner's activity. Pose, geometry, clipping, and color do not affect it.
    internal static PresentationStamp CanvasDepths(GameObject owner) =>
        new(Volatile.Read(ref _address[0]), Volatile.Read(ref _address[3]),
            Local(owner, PresentationReadRevision.Flags), CameraLayoutRevision);

    internal static RectListenerRevisions RectListener(GameObject owner)
    {
        var row = Row(owner);
        return new(Volatile.Read(ref row[(int)PresentationReadRevision.Extent]),
            Volatile.Read(ref row[(int)PresentationReadRevision.Flags]),
            Volatile.Read(ref row[(int)PresentationReadRevision.Enabled]));
    }

    // A resolved size and pivot. The size revision covers this object's and its ancestors' size inputs; the
    // object's own rect revision covers its pivot, which no size input counts. Moves change neither.
    internal static PresentationStamp Size(GameObject owner)
    {
        var row = Row(owner);
        return new(Volatile.Read(ref row[(int)PresentationReadRevision.Size]), CameraLayoutRevision,
            Volatile.Read(ref row[(int)PresentationReadRevision.Rect]));
    }

    internal static ulong Local(GameObject owner, PresentationReadRevision kind) =>
        Volatile.Read(ref Row(owner)[(int)kind]);

    internal static PresentationStamp Current(GameObject owner, PresentationReadRevision kind,
        bool cameraLayout = false, bool hierarchyActivity = false)
    {
        var row = Row(owner);
        return new(Volatile.Read(ref row[(int)kind]), cameraLayout ? CameraLayoutRevision : 0,
            hierarchyActivity ? Volatile.Read(ref row[(int)PresentationReadRevision.Flags]) : 0);
    }

    private static ulong* Row(GameObject owner)
    {
        var index = (ulong*)owner.RetirementStripe - (_address + RetirementOffset);
        return _rows + index * (int)PresentationReadRevision.Count;
    }
}
