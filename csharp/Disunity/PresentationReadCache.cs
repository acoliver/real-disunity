using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

internal enum PresentationReadRevision
{
    Parent, Children, Flags, Enabled, Rect, Transform, Camera, Canvas, CanvasRenderer, Extent,
    Count
}

internal readonly record struct PresentationStamp(ulong Local, ulong Shared, ulong HierarchyActivity);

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

    internal static ulong CancellationRevision => Volatile.Read(ref _address[SharedOffset + 1]);

    internal static PresentationStamp Current(GameObject owner, PresentationReadRevision kind,
        bool cameraLayout = false, bool hierarchyActivity = false)
    {
        var index = (ulong*)owner.RetirementStripe - (_address + RetirementOffset);
        var row = _rows + index * (int)PresentationReadRevision.Count;
        return new(Volatile.Read(ref row[(int)kind]), cameraLayout ? Volatile.Read(ref _address[SharedOffset]) : 0,
            hierarchyActivity ? Volatile.Read(ref row[(int)PresentationReadRevision.Flags]) : 0);
    }
}
