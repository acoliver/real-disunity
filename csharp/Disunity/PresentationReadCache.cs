using Disunity.Native;

namespace Disunity.Hosting;

[Flags]
internal enum PresentationRevisionMask
{
    None = 0,
    Hierarchy = 1,
    Activity = 2,
    Enabled = 4,
    RectTransform = 8,
    Transform = 16
}

internal readonly record struct PresentationStamp(ulong Hierarchy, ulong Activity, ulong Enabled,
    ulong RectTransform, ulong Transform);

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
    private static ulong* _revisionAddress;

    internal static void Initialize()
    {
        if (_revisionAddress != null) return;
        ulong* address;
        DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_revisions_address(&address));
        if (address == null) throw new InvalidOperationException("native presentation revisions address is null");
        _revisionAddress = address;
    }

    internal static PresentationStamp Current(PresentationRevisionMask mask) => new(
        ReadCounter(0, mask, PresentationRevisionMask.Hierarchy),
        ReadCounter(1, mask, PresentationRevisionMask.Activity),
        ReadCounter(2, mask, PresentationRevisionMask.Enabled),
        ReadCounter(3, mask, PresentationRevisionMask.RectTransform),
        ReadCounter(4, mask, PresentationRevisionMask.Transform));

    private static ulong ReadCounter(int index, PresentationRevisionMask mask, PresentationRevisionMask kind) =>
        (mask & kind) != 0 && _revisionAddress != null ? Volatile.Read(ref _revisionAddress[index]) : 0;
}
