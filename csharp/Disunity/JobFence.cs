using System.Runtime.ExceptionServices;

namespace Unity.Jobs;

/// <summary>
/// The completion state of one scheduled job: the number of parts still running, the exception a part threw, the exception
/// a dependency threw, and the work to start when the job finishes. A <see cref="JobHandle"/> names a fence by its id.
/// </summary>
internal sealed class JobFence
{
    private readonly object _lock = new();
    private int _remaining;
    private bool _done;
    private List<Action>? _continuations;
    private ExceptionDispatchInfo? _error;
    private ExceptionDispatchInfo? _inherited;

    internal JobFence(long id, int parts)
    {
        Id = id;
        _remaining = parts;
    }

    internal long Id { get; }
    internal bool IsDone => Volatile.Read(ref _done);

    /// <summary>The exception a part of the job threw, or else the one a dependency threw.</summary>
    internal ExceptionDispatchInfo? Error
    {
        get { lock (_lock) return _error ?? _inherited; }
    }

    internal void Fail(ExceptionDispatchInfo error)
    {
        lock (_lock) _error ??= error;
    }

    /// <summary>A dependency's failure, which a job that still runs after it keeps reachable through its own handle.</summary>
    internal void Inherit(ExceptionDispatchInfo? error)
    {
        if (error is null) return;
        lock (_lock) _inherited ??= error;
    }

    internal void PartDone()
    {
        if (Interlocked.Decrement(ref _remaining) == 0) Finish();
    }

    /// <summary>Runs <paramref name="next"/> when the job has finished: at once, on this thread, if it has.</summary>
    internal void WhenDone(Action next)
    {
        lock (_lock)
        {
            if (!_done)
            {
                (_continuations ??= []).Add(next);
                return;
            }
        }
        next();
    }

    /// <summary>Blocks until the job has finished. A failure is not thrown.</summary>
    internal void Wait()
    {
        if (IsDone) return;
        lock (_lock)
        {
            while (!_done) Monitor.Wait(_lock);
        }
    }

    /// <summary>Blocks until the job has finished and throws what it threw, with the stack it was thrown with.</summary>
    internal void Complete()
    {
        Wait();
        Error?.Throw();
    }

    private void Finish()
    {
        List<Action>? next;
        lock (_lock)
        {
            _done = true;
            next = _continuations;
            _continuations = null;
            Monitor.PulseAll(_lock);
        }
        JobScheduler.Retire(this);
        if (next is null) return;
        foreach (var continuation in next) continuation();
    }
}
