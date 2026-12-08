using Disunity.Hosting;

namespace UnityEngine;

public sealed partial class Texture2D
{
    private string? _pendingMips;
    private byte[]? _pendingBase;

    private void RequestMips(string bucket)
    {
        if (_mipCount <= 1 || !(_mipsDirty || _viewed)) return;
        _pendingMips = bucket;
        _pendingBase = null;
        _mipsDirty = false;
        _pixelsDirty = true;
        // A previously returned writable view can observe or change the array without calling us.
        if (_viewed) EnsureMips();
    }

    private void PreservePendingBase()
    {
        // If a newer request never arrives, a lower-mip read or Apply(false) still sees these mips.
        if (_pendingMips is not null && _pendingBase is null) _pendingBase = LevelBytes(0).ToArray();
    }

    private void DiscardPendingMips() => (_pendingMips, _pendingBase) = (null, null);

    private void ObserveMip(int level)
    {
        if (level != 0) EnsureMips();
    }

    private void EnsureMips()
    {
        if (_pendingMips is not { } bucket) return;
        using var timing = UpdateTiming.Measure(bucket);
        ReadOnlySpan<byte> source = _pendingBase is { } saved ? saved : LevelBytes(0);
        for (var level = 1; level < _mipCount; level++)
        {
            var target = LevelBytes(level);
            UpdateTiming.Count("texture_mip_regenerations", 1);
            UpdateTiming.Count("texture_mip_bytes_read", 4L * target.Length);
            UpdateTiming.Count("texture_mip_bytes_written", target.Length);
            TexelFormats.Downsample(_format, source, LevelWidth(level - 1), LevelHeight(level - 1),
                target, LevelWidth(level), LevelHeight(level));
            source = target;
        }
        DiscardPendingMips();
    }
}
