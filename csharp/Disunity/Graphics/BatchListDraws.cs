namespace UnityEngine.Rendering;

/// <summary>
/// The batch draws of a renderer list, recorded when the list is drawn. A list takes a draw of its culling's view when
/// its filter accepts it:
/// <list type="bullet">
/// <item>A list made by <c>CreateRendererList</c> accepts a draw whose material's render queue is inside the list's queue range
/// (bounds included), whose draw range shares a bit with the list's rendering layer mask, and whose draw range does not cast
/// shadows only. The host then tests the draw range's layer against the list and camera masks.</item>
/// <item>A list made by <c>CreateShadowRendererList</c> accepts a draw whose draw range casts shadows (any mode but off) and,
/// when enabled, shares a bit with the light's rendering layer mask. The host tests the draw range's layer against the camera mask.</item>
/// </list>
/// Every list of a camera asks the same draws, so a draw is recorded once for each list that accepts it. The draw's pass tags are
/// the list's: the pass names of the drawing settings, or <c>ShadowCaster</c> for a shadow list.
/// </summary>
internal sealed class BatchListDraws
{
    internal const string ShadowCasterTag = "ShadowCaster";

    // One array for every shadow list, so its encoded tags are built once.
    private static readonly string[] ShadowCasterTags = [ShadowCasterTag];

    private readonly IReadOnlyList<BatchDraw> _draws;
    private readonly string[] _tags;
    private readonly Func<BatchDraw, bool> _accepts;

    private BatchListDraws(IReadOnlyList<BatchDraw> draws, string[] tags, Func<BatchDraw, bool> accepts) => (_draws, _tags, _accepts) = (draws, tags, accepts);

    /// <summary>The draws of a drawing list: the pass names it draws, the queue range and the rendering layer mask it filters by.</summary>
    internal static BatchListDraws ForDrawing(BatchCull cull, string[] tags, RenderQueueRange queues, uint renderingLayerMask) =>
        new(cull.Draws, tags, draw => (draw.SplitVisibilityMask & 1) != 0 && InQueues(draw, queues)
            && (draw.Filter.renderingLayerMask & renderingLayerMask) != 0
            && draw.Filter.shadowCastingMode != ShadowCastingMode.ShadowsOnly);

    /// <summary>The draws of a shadow list. Its culling callback ran for this list alone and is not told which split it is for, so
    /// a draw's split visibility mask is not tested here.</summary>
    internal static BatchListDraws ForShadows(BatchCull cull, uint? lightRenderingLayers) =>
        new(cull.Draws, ShadowCasterTags, draw => draw.Filter.shadowCastingMode != ShadowCastingMode.Off
            && (!lightRenderingLayers.HasValue
                || (draw.Filter.renderingLayerMask & lightRenderingLayers.Value) != 0));

    private static bool InQueues(BatchDraw draw, RenderQueueRange queues)
    {
        if (!draw.Material) return false;
        var queue = draw.Material.renderQueue;
        return queue >= queues.lowerBound && queue <= queues.upperBound;
    }

    /// <summary>Records each accepted draw in the order the callbacks wrote them. Called when the buffer that draws the list runs.</summary>
    internal void Record(ulong list)
    {
        foreach (var draw in _draws)
        {
            if (_accepts(draw)) WorldGraphics.RecordDrawBatch(draw, _tags, list);
        }
    }
}
