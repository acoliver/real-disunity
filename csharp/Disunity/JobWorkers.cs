using System.Runtime.ExceptionServices;
using Unity.Jobs.LowLevel.Unsafe;

namespace Unity.Jobs;

/// <summary>
/// The pool of background threads that run job parts. Threads start when work first needs them. A worker whose index is
/// above <see cref="Count"/> takes no work, except that worker 1 always may, so a job queued before the count dropped to
/// zero still finishes.
/// </summary>
internal static class JobWorkers
{
    private readonly record struct Work(JobFence Fence, Action<int> Part, int Index);

    internal static readonly int Maximum = Math.Min(Math.Max(1, Environment.ProcessorCount - 1), JobsUtility.MaxJobThreadCount);

    private static readonly object Sync = new();
    private static readonly Queue<Work> Pending = new();
    private static int _count = Maximum;
    private static int _started;
    private static int _waiting;
    private static long _wakeups;

    /// <summary>Workers started so far; tests read it.</summary>
    internal static int Started { get { lock (Sync) return _started; } }

    /// <summary>Workers waiting for work; tests read it.</summary>
    internal static int Waiting { get { lock (Sync) return _waiting; } }

    /// <summary>How many waiting workers enqueues have woken in total; tests read it.</summary>
    internal static long Wakeups { get { lock (Sync) return _wakeups; } }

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
                Monitor.PulseAll(Sync);
            }
        }
    }

    internal static void Enqueue(JobFence fence, int parts, Action<int> part)
    {
        lock (Sync)
        {
            for (var index = 0; index < parts; index++) Pending.Enqueue(new Work(fence, part, index));
            StartThreads();
            Wake(parts);
        }
    }

    /// <summary>Wakes one waiting worker per new part. When some started workers are above the current count, a single
    /// wake could reach one that may not take work, so every waiter is woken. Called with <see cref="Sync"/> held.</summary>
    private static void Wake(int parts)
    {
        if (_waiting == 0) return;
        if (_started > Math.Max(_count, 1))
        {
            _wakeups += _waiting;
            Monitor.PulseAll(Sync);
            return;
        }
        var woken = Math.Min(parts, _waiting);
        _wakeups += woken;
        for (var i = 0; i < woken; i++) Monitor.Pulse(Sync);
    }

    private static void StartThreads()
    {
        var wanted = Math.Max(_count, 1);
        while (_started < wanted)
        {
            var index = ++_started;
            new Thread(() => Loop(index)) { IsBackground = true, Name = $"Disunity job worker {index}" }.Start();
        }
    }

    private static void Loop(int index)
    {
        _threadIndex = index;
        while (true) Run(Take(index));
    }

    private static Work Take(int index)
    {
        lock (Sync)
        {
            while (Pending.Count == 0 || index > Math.Max(_count, 1))
            {
                _waiting++;
                Monitor.Wait(Sync);
                _waiting--;
            }
            return Pending.Dequeue();
        }
    }

    private static void Run(Work work)
    {
        _executing = true;
        try
        {
            work.Part(work.Index);
        }
        catch (Exception error)
        {
            work.Fence.Fail(ExceptionDispatchInfo.Capture(error));
        }
        finally
        {
            _executing = false;
            work.Fence.PartDone();
        }
    }
}
