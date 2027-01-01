using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using Disunity.Hosting;
using Disunity.Native;
using Unity.Jobs.LowLevel.Unsafe;

namespace Unity.Jobs;

/// <summary>
/// Runs job parts on the engine's shared job pool, which starts no thread for C# alone. Each part is one pool job that holds
/// an assigned worker index from 1 to <see cref="Maximum"/> while it runs. A worker already running when the count is lowered
/// keeps its index until its part ends; with a count of zero, already queued parts still finish on worker 1.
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

    internal static Func<uint, DisunityResult?>? SubmitOverride;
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
            (List<Work> parts, ExceptionDispatchInfo? error) failed;
            lock (Sync)
            {
                _count = Math.Clamp(value, 0, Maximum);
                failed = StartWorkers();
            }
            FinishFailed(failed.parts, failed.error);
        }
    }

    internal static void Enqueue(JobFence fence, int parts, Action<int> part)
    {
        (List<Work> parts, ExceptionDispatchInfo? error) failed;
        lock (Sync)
        {
            for (var index = 0; index < parts; index++) Pending.AddLast(new Work(fence, part, index));
            failed = StartWorkers();
            if (_waitingJobs > 0) Monitor.PulseAll(Sync);
        }
        FinishFailed(failed.parts, failed.error);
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
        // A job can be the first engine call a program makes.
        DisunityHost.EnsureLoaded();
        uint workers;
        DisunityHost.ThrowIfError(NativeBindings.disunity_job_workers(&workers));
        return (int)Math.Clamp(workers, 1u, (uint)JobsUtility.MaxJobThreadCount);
    }

    /// <summary>Submits waiting parts or returns them with a submit error. Called with <see cref="Sync"/> held.</summary>
    private static (List<Work> parts, ExceptionDispatchInfo? error) StartWorkers()
    {
        var limit = Math.Max(_count, 1);
        for (var index = 1; index <= limit && _starting < Pending.Count; index++)
        {
            if (Busy[index]) continue;
            try
            {
                var result = SubmitOverride?.Invoke((uint)index) ?? NativeBindings.disunity_job_submit(&RunPart, (uint)index);
                DisunityHost.ThrowIfError(result);
            }
            catch (Exception error)
            {
                if (Busy.Any(busy => busy)) return ([], null);
                var parts = Pending.ToList();
                Pending.Clear();
                return (parts, ExceptionDispatchInfo.Capture(error));
            }
            Busy[index] = true;
            _starting++;
        }
        return ([], null);
    }

    private static void FinishFailed(List<Work> parts, ExceptionDispatchInfo? error)
    {
        if (error is null) return;
        foreach (var work in parts)
        {
            work.Fence.Fail(error);
            work.Fence.PartDone();
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void RunPart(uint worker)
    {
        Work work = default;
        var hasWork = false;
        var completionStarted = false;
        (List<Work> parts, ExceptionDispatchInfo? error) failed = ([], null);
        try
        {
            lock (Sync)
            {
                _starting--;
                if (worker > Math.Max(_count, 1))
                {
                    Busy[worker] = false;
                    failed = StartWorkers();
                }
                else if (Pending.First is { } next)
                {
                    work = next.Value;
                    Pending.RemoveFirst();
                    hasWork = true;
                }
                else
                {
                    Busy[worker] = false;
                }
            }
            if (!hasWork)
            {
                FinishFailed(failed.parts, failed.error);
                return;
            }
            (_threadIndex, _executing) = ((int)worker, true);
            Execute(work);
            (_threadIndex, _executing) = (0, false);
            lock (Sync)
            {
                Busy[worker] = false;
                failed = StartWorkers();
            }
            FinishFailed(failed.parts, failed.error);
            completionStarted = true;
            work.Fence.PartDone();
        }
        catch (Exception error)
        {
            (_threadIndex, _executing) = (0, false);
            if (hasWork && !completionStarted)
            {
                work.Fence.Fail(ExceptionDispatchInfo.Capture(error));
                try { work.Fence.PartDone(); } catch { }
            }
        }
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
