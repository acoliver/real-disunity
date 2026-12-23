namespace Disunity.Hosting;

internal enum RectFlushWork { OwnerProbe, Queued, Visit, SizeRead, NativeMiss, Callback, Count }

// Value-type specialization leaves the uninstrumented loop without counter work.
internal interface IRectFlushStats
{
    void Add(RectFlushWork work, int count = 1);
}

internal readonly struct NoRectFlushStats : IRectFlushStats
{
    public void Add(RectFlushWork work, int count) { }
}

internal readonly struct RectFlushStats : IRectFlushStats
{
    [ThreadStatic] internal static Action<int[]>? Observe;
    private readonly int[] _counts;

    internal RectFlushStats(int[] counts) => _counts = counts;
    public void Add(RectFlushWork work, int count) => _counts[(int)work] += count;
}
