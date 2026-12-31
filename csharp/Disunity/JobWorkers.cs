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
    private static readonly LinkedList<Work> Pending = new();
    private static readonly bool[] Busy = new bool[Maximum + 1];
    private static int _count = Maximum;
    // Pool jobs submitted that have not looked for a part yet.
    // It can exceed Pending when a waiting job took a part first.
    private static int _starting;
    private static int _waitingJobs;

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
            for (var index = 0; index < parts; index++) Pending.AddLast(new Work(fence, part, index));
            StartWorkers();
            if (_waitingJobs > 0) Monitor.PulseAll(Sync);
        }
    }

    /// <summary>
    /// Waits for <paramref name="fence"/> on a thread that is running a job. The thread meanwhile runs queued parts of the
    /// awaited job and of the jobs it depends on, because they may have no other worker left. It leaves other parts alone:
    /// one of those could wait for the job this thread is in the middle of, and neither would finish.
    /// </summary>
    internal static void WaitInJob(JobFence fence)
    {
        var needed = fence.WithDependencies();
        while (true)
        {
            Work work = default;
            lock (Sync)
            {
                while (!fence.IsDone && !TryTake(needed, out work))
                {
                    _waitingJobs++;
                    Monitor.Wait(Sync);
                    _waitingJobs--;
                }
                if (fence.IsDone) return;
            }
            Execute(work);
            work.Fence.PartDone();
        }
    }

    /// <summary>Takes the first queued part of a needed job. Called with <see cref="Sync"/> held.</summary>
    private static bool TryTake(HashSet<JobFence> needed, out Work work)
    {
        for (var node = Pending.First; node is not null; node = node.Next)
        {
            if (!needed.Contains(node.Value.Fence)) continue;
            work = node.Value;
            Pending.Remove(node);
            return true;
        }
        work = default;
        return false;
    }

    /// <summary>Lets jobs in <see cref="WaitInJob"/> look at their fence again after a fence has finished.</summary>
    internal static void WakeWaitingJobs()
    {
        lock (Sync)
        {
            if (_waitingJobs > 0) Monitor.PulseAll(Sync);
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
            if (Pending.First is not { } next)
            {
                Busy[worker] = false;
                return;
            }
            work = next.Value;
            Pending.RemoveFirst();
        }
        (_threadIndex, _executing) = ((int)worker, true);
        Execute(work);
        (_threadIndex, _executing) = (0, false);
        lock (Sync)
        {
            Busy[worker] = false;
            StartWorkers();
        }
        work.Fence.PartDone();
    }

    private static void Execute(Work work)
    {
        try
        {
            work.Part(work.Index);
        }
        catch (Exception error)
        {
            work.Fence.Fail(ExceptionDispatchInfo.Capture(error));
        }
    }
}
