namespace UnityEngine.Rendering;

/// <summary>
/// The splits the last <see cref="ScriptableRenderContext.CullShadowCasters"/> on one culling result passed, and how many shadow
/// lists each light has made since. <see cref="ShadowDrawingSettings"/> names a light and no split, so a list takes the split at its
/// position among the lists of its light. <see cref="ScriptableRenderContext.Cull"/> makes one, and every copy of its result shares it.
/// </summary>
internal sealed class ShadowSplitPositions
{
    private ShadowSplitData[] _splits = [];
    private RangeInt[] _ranges = [];
    private int[] _positions = [];

    /// <summary>Copies the splits and each light's range, because the caller may dispose its arrays, and starts every light at its
    /// first split. Arrays that were never created hold nothing. A range outside the split buffer throws
    /// <see cref="ArgumentException"/> and leaves the earlier splits and positions.</summary>
    public void Replace(ShadowCastersCullingInfos infos)
    {
        var splitCount = infos.splitBuffer.Length;
        var ranges = new RangeInt[infos.perLightInfos.Length];
        for (var light = 0; light < ranges.Length; light++)
        {
            var range = ranges[light] = infos.perLightInfos[light].splitRange;
            if (range.start < 0 || range.length < 0 || range.start > splitCount - range.length)
                throw new ArgumentException($"ScriptableRenderContext.CullShadowCasters: light {light} split range {range.start}+{range.length} "
                    + $"is outside split buffer length {splitCount}", nameof(infos));
        }
        (_splits, _ranges, _positions) = (infos.splitBuffer.ToArray(), ranges, new int[ranges.Length]);
    }

    /// <summary>Counts one more list of the light and returns the split it culls with: <paramref name="own"/> unless that is the
    /// default value, otherwise the light's split at the list's position, or the default value when the light has no split there.</summary>
    public ShadowSplitData Next(int light, ShadowSplitData own)
    {
        if (light >= _ranges.Length) return own;
        var position = _positions[light]++;
        if (own != default) return own;
        var range = _ranges[light];
        return position < range.length ? _splits[range.start + position] : default;
    }
}
