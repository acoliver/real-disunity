namespace UnityEngine.Profiling;

/// <summary>
/// Memory figures of the managed runtime. The engine has no profiler, so the sizes come from the .NET
/// garbage collector: that is the engine's choice of what the Mono heap numbers mean here.
/// </summary>
public static class Profiler
{
    // The collector measures its heap only when it collects, while the used figure is live. The heap
    // reported stays at least one step above what is in use, so that a caller reading the heap and then
    // the used figure does not see more in use than the heap holds.
    private const long HeapStep = 4 * 1024 * 1024;

    /// <summary>The size of the managed heap in bytes, more than what is in use at the call.</summary>
    public static long GetMonoHeapSizeLong() =>
        Math.Max(GC.GetGCMemoryInfo().HeapSizeBytes, (GetMonoUsedSizeLong() / HeapStep + 2) * HeapStep);

    /// <summary>The managed memory in use in bytes, without forcing a collection.</summary>
    public static long GetMonoUsedSizeLong() => GC.GetTotalMemory(forceFullCollection: false);

    /// <summary>The managed memory in use in bytes; the same figure as <see cref="GetMonoUsedSizeLong"/>.</summary>
    public static long usedHeapSizeLong => GetMonoUsedSizeLong();
}
