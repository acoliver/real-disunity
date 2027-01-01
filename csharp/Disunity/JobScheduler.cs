using System.Collections.Concurrent;
using System.Runtime.ExceptionServices;

namespace Unity.Jobs;

/// <summary>
/// Starts jobs on the worker pool and keeps the fences their handles name. A handle holds only a fence id, so it can sit in a
/// native array; a fence leaves the table when its job finishes without an error. A failed fence stays so every
/// <see cref="JobHandle.Complete"/> on it throws again, until the world unloads.
/// </summary>
internal static class JobScheduler
{
    private static readonly ConcurrentDictionary<long, JobFence> Fences = new();
    private static readonly object IdleLock = new();
    private static long _lastId;
    private static int _outstanding;

    /// <summary>The fence a handle names, or null when the handle is default or its job finished without an error.</summary>
    internal static JobFence? Find(long id) => id != 0 && Fences.TryGetValue(id, out var fence) ? fence : null;

    /// <summary>One job as one part: it runs after <paramref name="dependsOn"/> on a worker, or on this thread with no workers.</summary>
    internal static JobHandle Schedule(JobHandle dependsOn, Action job) => Schedule(dependsOn, 1, _ => job());

    /// <summary>Runs <paramref name="job"/> on this thread after <paramref name="dependsOn"/> has finished.</summary>
    internal static JobHandle RunNow(JobHandle dependsOn, Action job) => RunInline(dependsOn, 1, _ => job());

    /// <summary>
    /// A job of <paramref name="parts"/> parts, each calling <paramref name="part"/> with its index. The parts are queued when
    /// the dependency has finished, so a waiting job holds no worker. A failed dependency does not stop the job; its exception
    /// is kept for the job's handle.
    /// </summary>
    internal static JobHandle Schedule(JobHandle dependsOn, int parts, Action<int> part)
    {
        if (parts <= 0) return dependsOn;
        if (JobWorkers.Count == 0) return RunInline(dependsOn, parts, part);
        var dependency = Find(dependsOn.Id);
        var fence = NewFence(parts, dependency is null ? [] : [dependency]);
        if (dependency is null) JobWorkers.Enqueue(fence, parts, part);
        else dependency.WhenDone(() =>
        {
            fence.Inherit(dependency.Error);
            JobWorkers.Enqueue(fence, parts, part);
        });
        return new JobHandle(fence.Id);
    }

    /// <summary>
    /// A job over [0, <paramref name="length"/>) in batches of <paramref name="batchSize"/> that parts take from one counter,
    /// each part calling the function <paramref name="newPart"/> makes for it, which runs on the part's own copy of the job.
    /// </summary>
    internal static JobHandle ScheduleParallelFor(JobHandle dependsOn, int length, int batchSize, Func<Action<int>> newPart)
    {
        if (length <= 0) return dependsOn;
        var batch = Math.Max(batchSize, 1);
        var batches = (int)(((long)length + batch - 1) / batch);
        var cursor = new BatchCursor();
        var parts = Math.Clamp(JobWorkers.Count, 1, batches);
        return Schedule(dependsOn, parts, _ => RunBatches(newPart(), length, batch, cursor));
    }

    private sealed class BatchCursor
    {
        public int Next;
    }

    private static void RunBatches(Action<int> execute, int length, int batch, BatchCursor cursor)
    {
        while (true)
        {
            var begin = (long)(Interlocked.Increment(ref cursor.Next) - 1) * batch;
            if (begin >= length) return;
            var end = (int)Math.Min(begin + batch, length);
            for (var index = (int)begin; index < end; index++) execute(index);
        }
    }

    private static JobHandle RunInline(JobHandle dependsOn, int parts, Action<int> part)
    {
        var inherited = WaitQuietly(dependsOn);
        for (var index = 0; index < parts; index++) part(index);
        return Failed(inherited);
    }

    /// <summary>Waits for a job to finish and returns the exception it or its dependencies threw, if any.</summary>
    private static ExceptionDispatchInfo? WaitQuietly(JobHandle handle)
    {
        var fence = Find(handle.Id);
        if (fence is null) return null;
        fence.Wait();
        return fence.Error;
    }

    /// <summary>A finished job that carries <paramref name="error"/>, or a default handle when there is none.</summary>
    private static JobHandle Failed(ExceptionDispatchInfo? error)
    {
        if (error is null) return default;
        var fence = NewFence(1, []);
        fence.Inherit(error);
        fence.PartDone();
        return new JobHandle(fence.Id);
    }

    /// <summary>A handle that finishes when every handle has, and carries the first exception any of them threw.</summary>
    internal static JobHandle Combine(ReadOnlySpan<JobHandle> handles)
    {
        var fences = new List<JobFence>();
        foreach (var handle in handles)
            if (Find(handle.Id) is { } fence) fences.Add(fence);
        if (fences.Count == 0) return default;
        if (fences.Count == 1) return new JobHandle(fences[0].Id);
        var combined = NewFence(fences.Count, [.. fences]);
        foreach (var fence in fences)
            fence.WhenDone(() =>
            {
                combined.Inherit(fence.Error);
                combined.PartDone();
            });
        return new JobHandle(combined.Id);
    }

    /// <summary>Waits for every handle, then throws the first exception among them.</summary>
    internal static void CompleteAll(ReadOnlySpan<JobHandle> handles)
    {
        ExceptionDispatchInfo? first = null;
        foreach (var handle in handles)
        {
            var fence = Find(handle.Id);
            if (fence is null) continue;
            fence.Wait();
            first ??= fence.Error;
        }
        first?.Throw();
    }

    /// <summary>
    /// Waits until no job is pending or running, whether or not anyone completed it, and forgets the failures nobody asked
    /// for. A world unloads through this so the native memory its jobs use outlives them.
    /// </summary>
    internal static void WaitForAll()
    {
        lock (IdleLock)
        {
            while (_outstanding > 0) Monitor.Wait(IdleLock);
        }
        foreach (var (id, fence) in Fences)
            if (fence.IsDone) Fences.TryRemove(id, out _);
    }

    internal static void Retire(JobFence fence)
    {
        if (fence.Error is null) Fences.TryRemove(fence.Id, out _);
        lock (IdleLock)
        {
            if (--_outstanding == 0) Monitor.PulseAll(IdleLock);
        }
    }

    private static JobFence NewFence(int parts, JobFence[] dependencies)
    {
        var fence = new JobFence(Interlocked.Increment(ref _lastId), parts, dependencies);
        Fences[fence.Id] = fence;
        lock (IdleLock) _outstanding++;
        return fence;
    }
}
