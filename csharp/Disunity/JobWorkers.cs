using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using Disunity.Hosting;
using Disunity.Native;
using Unity.Jobs.LowLevel.Unsafe;

namespace Unity.Jobs;

/// <summary>
/// Runs job parts on the engine's shared job pool, which starts no thread for C# alone. Each part is one pool job that holds
/// a worker index from 1 to <see cref="Count"/> while it runs. With a count of zero, parts that were already queued still
/// finish on worker 1.
/// </summary>
internal static unsafe class JobWorkers
{
    private readonly record struct Work(JobFence Fence, Action<int> Part, int Index);

    internal static readonly int Maximum = PoolWorkers();

    private static readonly object Sync = new();
    private static readonly Queue<Work> Pending = new();
    private static readonly bool[] Busy = new bool[Maximum + 1];
    private static int _count = Maximum;
    // Pool jobs submitted that have not taken their part yet; never more than Pending holds.
    private static int _starting;

    [ThreadStatic] private static int _threadIndex;
    [ThreadStatic] private static bool _executing;

    internal static bool IsExecuting => _executing;
    internal static int ThreadIndex => _threadIndex;

    /// <summary>The workers jobs may use, 0 to Maximum. With none, jobs run on the scheduling thread when scheduled.</summary>
    internal static int Count
    {
        get { lock (Sync) return _count; }
        set
        {
            lock (Sync)
            {
                _count = Math.Clamp(value, 0, Maximum);
                StartWorkers();
            }
        }
    }

    internal static void Enqueue(JobFence fence, int parts, Action<int> part)
    {
        lock (Sync)
        {
            for (var index = 0; index < parts; index++) Pending.Enqueue(new Work(fence, part, index));
            StartWorkers();
        }
    }

    private static int PoolWorkers()
    {
        uint workers;
        DisunityHost.ThrowIfError(NativeBindings.disunity_job_workers(&workers));
        return (int)Math.Clamp(workers, 1u, (uint)JobsUtility.MaxJobThreadCount);
    }

    /// <summary>Submits a pool job for each waiting part that a free worker index allows. Called with <see cref="Sync"/> held.</summary>
    private static void StartWorkers()
    {
        var limit = Math.Max(_count, 1);
        for (var index = 1; index <= limit && _starting < Pending.Count; index++)
        {
            if (Busy[index]) continue;
            DisunityHost.ThrowIfError(NativeBindings.disunity_job_submit(&RunPart, (uint)index));
            Busy[index] = true;
            _starting++;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void RunPart(uint worker)
    {
        Work work;
        lock (Sync)
        {
            _starting--;
            work = Pending.Dequeue();
        }
        (_threadIndex, _executing) = ((int)worker, true);
        try
        {
            work.Part(work.Index);
        }
        catch (Exception error)
        {
            work.Fence.Fail(ExceptionDispatchInfo.Capture(error));
        }
        (_threadIndex, _executing) = (0, false);
        lock (Sync)
        {
            Busy[worker] = false;
            StartWorkers();
        }
        work.Fence.PartDone();
    }
}
