using Disunity.Hosting;
using Disunity.Native;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using Unity.Jobs.LowLevel.Unsafe;

/// <summary>
/// Scheduled jobs run on worker threads. Independent jobs overlap, a job waits for its dependencies without holding a
/// worker, a handle reports whether its job has finished, Complete rethrows what the job threw, and unloading the world
/// waits for jobs nobody completed. With no workers every job runs at once on the scheduling thread.
/// Every wait in a job is bounded only so a broken engine fails the test instead of hanging it; no check measures time.
/// </summary>
internal static unsafe class JobWorkerTests
{
    private static readonly TimeSpan Bound = TimeSpan.FromSeconds(10);

    private static readonly (string Name, Action Check)[] Checks =
    [
        ("independent jobs overlap", IndependentJobsOverlap),
        ("a consumer sees every producer after CombineDependencies", ConsumerSeesCombinedProducers),
        ("a handle is incomplete until its job is released", HandleReportsTheRealState),
        ("parallel-for covers every index once", ParallelForCoversEveryIndexOnce),
        ("an indexed job runs in order on one worker", IndexedJobRunsInOrderOnOneWorker),
        ("one worker and no workers give the same results", WorkerCountsGiveTheSameResults),
        ("Complete rethrows what the job threw", CompleteRethrowsTheJobsException),
        ("a failed dependency reaches the dependent handle", AFailedDependencyReachesTheDependent),
        ("UnloadWorld waits for pending jobs", UnloadWorldWaitsForPendingJobs),
        ("NativeArray.Dispose(handle) frees after the job", DisposeWaitsForTheJob),
        ("low-level scheduling modes", LowLevelSchedulingModes),
        ("parts that run together have different thread indexes", RunningPartsHaveTheirOwnIndex),
        ("a null reference in a job reaches Complete", ANullReferenceReachesComplete),
        ("failed pool submits finish their own fences and recover", FailedPoolSubmitsRecover),
        ("a submit failure while another worker is busy leaves work queued", SubmitFailureWaitsForBusyWorker),
        ("a worker-limit change handles a failed submit without losing queued work", CountSetterSubmitFailure),
        ("a lowered worker limit checks busy indexes above the limit", LoweredLimitSubmitFailureWaitsForBusyWorker),
        ("a submit failure after a part finishes fails only the queued fence", RunPartSubmitFailureKeepsFinishedFence),
        ("a job can complete queued jobs on the only worker", AJobCompletesQueuedJobsOnTheOnlyWorker),
        ("a waiting job leaves unrelated queued jobs alone", AWaitingJobLeavesUnrelatedJobsAlone),
    ];

    [ManagedTest("job-workers", Library = LibraryUse.Before, InFullRun = true, Order = 120)]
    public static void Run()
    {
        var failures = new List<string>();
        try
        {
            foreach (var (name, check) in Checks) RunCheck(name, check, failures);
        }
        finally
        {
            JobsUtility.ResetJobWorkerCount();
        }
        if (failures.Count != 0)
            throw new InvalidOperationException($"{failures.Count} of {Checks.Length} job worker checks failed:\n{string.Join("\n", failures)}");
        Console.WriteLine("PASS: jobs run on worker threads with real handles, dependencies, errors and teardown");
    }

    private static void RunCheck(string name, Action check, List<string> failures)
    {
        JobsUtility.ResetJobWorkerCount();
        try
        {
            check();
            Console.WriteLine($"ok: {name}");
        }
        catch (Exception error)
        {
            failures.Add($"{name}: {error.Message}");
            Console.WriteLine($"FAIL: {name}: {error.Message}");
        }
        finally
        {
            JobsUtility.ResetJobWorkerCount();
        }
    }

    private static void RequireWorkers(int count = 1) =>
        Expect.That(JobsUtility.JobWorkerMaximumCount >= count, $"the engine has {JobsUtility.JobWorkerMaximumCount} job workers, expected at least {count}");

    private static void IndependentJobsOverlap()
    {
        RequireWorkers();
        if (JobsUtility.JobWorkerMaximumCount < 2)
        {
            Console.WriteLine("note: fewer than two job workers on this machine, overlap is not checked");
            return;
        }
        var log = new EventLog();
        var (startedA, startedB) = (new Gate(), new Gate());
        var first = new OverlapJob { Id = 1, Mine = startedA, Other = startedB, Log = log }.Schedule();
        var second = new OverlapJob { Id = 2, Mine = startedB, Other = startedA, Log = log }.Schedule();
        JobHandle.CompleteAll(ref first, ref second);
        var events = log.Snapshot();
        Expect.Equal(4, events.Length, "events recorded");
        Expect.That(events.Take(2).All(e => e.StartsWith("start")) && events.Skip(2).All(e => e.StartsWith("end")),
            $"both jobs started before either finished: [{string.Join(", ", events)}]");
    }

    private static void ConsumerSeesCombinedProducers()
    {
        RequireWorkers();
        Func<JobHandle[], JobHandle>[] combiners =
        [
            handles => JobHandle.CombineDependencies(handles[0], handles[1]),
            handles => JobHandle.CombineDependencies(handles[0], handles[1], default),
            handles =>
            {
                var array = new NativeArray<JobHandle>(handles, Allocator.TempJob);
                var combined = JobHandle.CombineDependencies(array);
                array.Dispose();
                return combined;
            },
            handles =>
            {
                var array = new NativeArray<JobHandle>(handles, Allocator.TempJob);
                var combined = JobHandle.CombineDependencies(new NativeSlice<JobHandle>(array));
                array.Dispose();
                return combined;
            },
        ];
        for (var variant = 0; variant < combiners.Length; variant++)
        {
            var data = new NativeArray<int>(3, Allocator.TempJob);
            var release = new Gate();
            var producers = new[]
            {
                new BlockedWriteJob { Data = data, Slot = 0, Value = 7, Release = release }.Schedule(),
                new BlockedWriteJob { Data = data, Slot = 1, Value = 5, Release = release }.Schedule(),
            };
            var consumer = new CombineSumJob { Data = data }.Schedule(combiners[variant](producers));
            Expect.That(!consumer.IsCompleted, $"variant {variant}: the consumer cannot finish while its producers wait");
            release.Open();
            consumer.Complete();
            Expect.Equal(7005, data[2], $"variant {variant}: the consumer saw both producers' writes");
            data.Dispose();
        }
    }

    // Old World schedules many one-part jobs per update. Waking every idle worker for each one cost the scheduling thread
    // about 370 samples in the RomeTurn42 profile (gpujob 001548), in the wake call alone.
    private struct ClaimIndexJob : IJobParallelFor
    {
        [NativeDisableUnsafePtrRestriction] public int* InUse;
        [NativeDisableUnsafePtrRestriction] public int* Shared;
        public Meeting Overlap;

        public void Execute(int index)
        {
            var threadIndex = JobsUtility.ThreadIndex;
            if ((uint)threadIndex >= (uint)JobsUtility.ThreadIndexCount) throw new InvalidOperationException($"thread index {threadIndex} is out of range");
            var mine = InUse + threadIndex;
            if (Interlocked.Increment(ref *mine) != 1) Interlocked.Increment(ref *Shared);
            Overlap.Arrive();
            Thread.SpinWait(200);
            Interlocked.Decrement(ref *mine);
        }
    }

    private static void RunningPartsHaveTheirOwnIndex()
    {
        RequireWorkers();
        var inUse = new NativeArray<int>(JobsUtility.ThreadIndexCount, Allocator.TempJob);
        var shared = new NativeArray<int>(1, Allocator.TempJob);
        var overlap = new Meeting(Math.Min(2, JobsUtility.JobWorkerMaximumCount));
        var job = new ClaimIndexJob { InUse = (int*)inUse.GetUnsafePtr(), Shared = (int*)shared.GetUnsafePtr(), Overlap = overlap };
        var first = job.Schedule(2, 1);
        var second = job.Schedule(2, 1);
        JobHandle.CompleteAll(ref first, ref second);
        var clashes = shared[0];
        inUse.Dispose();
        shared.Dispose();
        Expect.Equal(0, clashes, "parts that ran beside another part with the same thread index");
    }

    private struct NullReferenceJob : IJob
    {
        public void Execute() => ReadLength(null!);

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        private static int ReadLength(string text) => text.Length;
    }

    private static void ANullReferenceReachesComplete()
    {
        RequireWorkers();
        var handle = new NullReferenceJob().Schedule();
        Expect.Throws<NullReferenceException>(handle.Complete, "a null reference on a pool thread");
    }

    private struct NestedCompleteJob : IJob
    {
        public NativeArray<int> Counter;
        public NativeArray<int> Thread;

        public void Execute()
        {
            var first = new CountJob { Counter = Counter }.Schedule();
            new CountJob { Counter = Counter }.Schedule(first).Complete();
            Counter[0] *= 10;
            Thread[0] = JobsUtility.IsExecutingJob ? JobsUtility.ThreadIndex : -1;
        }
    }

    private static void AJobCompletesQueuedJobsOnTheOnlyWorker()
    {
        RequireWorkers();
        JobsUtility.JobWorkerCount = 1;
        var counter = new NativeArray<int>(1, Allocator.TempJob);
        var thread = new NativeArray<int>(1, Allocator.TempJob);
        var handle = new NestedCompleteJob { Counter = counter, Thread = thread }.Schedule();
        var finished = SpinWait.SpinUntil(() => handle.IsCompleted, Bound);
        if (!finished)
        {
            JobsUtility.ResetJobWorkerCount();
            throw new TimeoutException("a job that completes queued jobs did not finish with one worker; native data remains allocated");
        }
        handle.Complete();
        var (count, index) = (counter[0], thread[0]);
        counter.Dispose();
        thread.Dispose();
        Expect.Equal(20, count, "both queued jobs ran before Complete returned");
        Expect.Equal(1, index, "the waiting job keeps its thread index");
    }

    private struct GatedNestedJob : IJob
    {
        public Gate Release;
        public NativeArray<int> Counter;

        public void Execute()
        {
            Release.Wait("the nesting job was not released");
            new CountJob { Counter = Counter }.Schedule().Complete();
        }
    }

    private struct SeesFinishedJob : IJob
    {
        public JobHandle Other;
        public NativeArray<int> Seen;

        public void Execute()
        {
            // Bounded in place of Other.Complete(), which would hang the test run instead of failing it.
            var other = Other;
            Seen[0] = SpinWait.SpinUntil(() => other.IsCompleted, Bound) ? 1 : 0;
        }
    }

    private static void AWaitingJobLeavesUnrelatedJobsAlone()
    {
        RequireWorkers();
        JobsUtility.JobWorkerCount = 1;
        var counter = new NativeArray<int>(1, Allocator.TempJob);
        var seen = new NativeArray<int>(1, Allocator.TempJob);
        var release = new Gate();
        var nesting = new GatedNestedJob { Release = release, Counter = counter }.Schedule();
        var watching = new SeesFinishedJob { Other = nesting, Seen = seen }.Schedule();
        release.Open();
        var finished = SpinWait.SpinUntil(() => nesting.IsCompleted && watching.IsCompleted, 2 * Bound);
        if (!finished)
        {
            JobsUtility.ResetJobWorkerCount();
            throw new TimeoutException("nested and unrelated jobs did not finish; native data remains allocated");
        }
        JobHandle.CompleteAll(ref nesting, ref watching);
        var (count, finishedValue) = (counter[0], seen[0]);
        counter.Dispose();
        seen.Dispose();
        Expect.Equal(1, count, "the nested job ran");
        Expect.Equal(1, finishedValue, "the queued job that waits for the nesting job did not run inside it");
    }

    private static DisunityResult SubmitFailure() => new() { code = 3, detail = 5 };

    private static void FailNextSubmit() => FailSubmits(1);

    private static void FailSubmits(int attempts)
    {
        var remaining = attempts;
        JobWorkers.SubmitOverride = _ => Interlocked.Decrement(ref remaining) >= 0 ? SubmitFailure() : null;
    }

    private static void FailedPoolSubmitsRecover()
    {
        RequireWorkers(2);
        var calls = new NativeArray<int>(3, Allocator.TempJob);
        FailNextSubmit();
        var failed = new IndexedCountJob { Counter = calls }.Schedule(3, 1);
        Expect.Throws<DisunityException>(failed.Complete, "the failed multi-part fence reports its submit error");
        Expect.Equal(0, calls[0] + calls[1] + calls[2], "parts from a failed submit were not run");

        var dependent = new CountJob { Counter = calls }.Schedule(failed);
        Expect.Throws<DisunityException>(dependent.Complete, "the dependent carries the submit failure");
        Expect.Equal(1, calls[0], "the dependent job still ran");

        var recovered = new CountJob { Counter = calls }.Schedule();
        recovered.Complete();
        Expect.Equal(2, calls[0], "a later schedule submits normally");
        calls.Dispose();
        JobWorkers.SubmitOverride = null;
    }

    private static void SubmitFailureWaitsForBusyWorker()
    {
        RequireWorkers(2);
        var calls = new NativeArray<int>(2, Allocator.TempJob);
        var release = new Gate();
        var started = new Gate();
        try
        {
            var running = new GatedCountJob { Counter = calls, Release = release, Started = started }.Schedule();
            started.Wait("the first job did not start");
            FailNextSubmit();
            var queued = new CountJob { Counter = calls }.Schedule();
            release.Open();
            JobHandle.CompleteAll(ref running, ref queued);
            Expect.Equal(2, calls[0], "the failed submit left queued work for the running worker to dispatch");
            calls.Dispose();
        }
        finally
        {
            release.Open();
            JobWorkers.SubmitOverride = null;
        }
    }

    private static void LoweredLimitSubmitFailureWaitsForBusyWorker()
    {
        RequireWorkers(2);
        var calls = new NativeArray<int>(3, Allocator.TempJob);
        var firstRelease = new Gate();
        var firstStarted = new Gate();
        var secondRelease = new Gate();
        try
        {
            var first = new GatedCountJob { Counter = calls, Release = firstRelease, Started = firstStarted }.Schedule();
            firstStarted.Wait("the first job did not start");
            var secondStarted = new Gate();
            var second = new GatedCountJob { Counter = calls, Release = secondRelease, Started = secondStarted }.Schedule();
            secondStarted.Wait("the second worker did not start");
            JobsUtility.JobWorkerCount = 1;
            var queued = new CountJob { Counter = calls }.Schedule();
            FailSubmits(2);
            firstRelease.Open();
            first.Complete();
            secondRelease.Open();
            second.Complete();
            Expect.Throws<DisunityException>(queued.Complete, "worker 2 retries pending work after leaving the lowered limit");
            Expect.Equal(2, calls[0], "the failed queued part did not run and neither finished job was failed");
            calls.Dispose();
        }
        finally
        {
            firstRelease.Open();
            secondRelease.Open();
            JobWorkers.SubmitOverride = null;
        }
    }

    private static void CountSetterSubmitFailure()
    {
        RequireWorkers(2);
        var calls = new NativeArray<int>(2, Allocator.TempJob);
        JobsUtility.JobWorkerCount = 1;
        var release = new Gate();
        var started = new Gate();
        try
        {
            var running = new GatedCountJob { Counter = calls, Release = release, Started = started }.Schedule();
            started.Wait("the first job did not start");
            var queued = new CountJob { Counter = calls }.Schedule();
            FailNextSubmit();
            JobsUtility.JobWorkerCount = 2;
            release.Open();
            JobHandle.CompleteAll(ref running, ref queued);
            Expect.Equal(2, calls[0], "the queued part ran after a failed submit from the worker-count setter");
            calls.Dispose();
        }
        finally
        {
            release.Open();
            JobWorkers.SubmitOverride = null;
        }
    }

    private static void RunPartSubmitFailureKeepsFinishedFence()
    {
        RequireWorkers();
        var calls = new NativeArray<int>(2, Allocator.TempJob);
        JobsUtility.JobWorkerCount = 1;
        var release = new Gate();
        var started = new Gate();
        try
        {
            var finished = new GatedCountJob { Counter = calls, Release = release, Started = started }.Schedule();
            started.Wait("the first job did not start");
            var queued = new CountJob { Counter = calls }.Schedule();
            JobWorkers.SubmitOverride = _ => SubmitFailure();
            release.Open();
            finished.Complete();
            Expect.Throws<DisunityException>(queued.Complete, "the queued job owns the submit error");
            Expect.Equal(1, calls[0], "the completed job was not given the later submit failure");
            calls.Dispose();
        }
        finally
        {
            release.Open();
            JobWorkers.SubmitOverride = null;
        }
    }

    private unsafe struct GatedCountJob : IJob
    {
        public NativeArray<int> Counter;
        public Gate Release;
        public Gate Started;

        public void Execute()
        {
            Started.Open();
            Release.Wait("the held job was not released");
            Interlocked.Increment(ref *(int*)Counter.GetUnsafePtr());
        }
    }

    private static void HandleReportsTheRealState()
    {
        RequireWorkers();
        var release = new Gate();
        var data = new NativeArray<int>(2, Allocator.TempJob);
        var handle = new BlockedWriteJob { Data = data, Slot = 0, Value = 3, Release = release }.Schedule();
        var other = new BlockedWriteJob { Data = data, Slot = 1, Value = 4, Release = release }.Schedule();
        JobHandle.ScheduleBatchedJobs();
        Expect.That(!handle.IsCompleted, "a handle is incomplete while its job waits");
        var same = handle;
        Expect.That(handle == same && handle != other && handle.Equals((object)same) && handle.GetHashCode() == same.GetHashCode(),
            "handles of one job are equal and handles of two jobs differ");
        Expect.That(default(JobHandle).IsCompleted && default(JobHandle) != handle, "a default handle is a complete job");
        release.Open();
        handle.Complete();
        Expect.That(handle.IsCompleted && data[0] == 3, "a handle is complete after Complete, with the job's writes visible");
        other.Complete();
        handle.Complete();
        Expect.That(other.IsCompleted && data[1] == 4, "completing a finished handle again changes nothing");
        data.Dispose();
    }

    private static void ParallelForCoversEveryIndexOnce()
    {
        RequireWorkers();
        foreach (var (length, batch) in new[] { (1001, 7), (1001, 1), (1001, 5000), (64, 0), (0, 3) })
        {
            var hits = new NativeArray<int>(length, Allocator.TempJob);
            var viaParallelFor = new HitJob { Hits = hits }.Schedule(length, batch);
            Expect.That(length != 0 || viaParallelFor.IsCompleted, "an empty range completes at once");
            viaParallelFor.Complete();
            Expect.That(hits.ToArray().All(count => count == 1), $"IJobParallelFor length {length} batch {batch} visits each index once");
            var viaFor = new ForHitJob { Hits = hits }.ScheduleParallel(length, batch, default);
            Expect.That(length != 0 || viaFor.IsCompleted, "an empty indexed range completes at once");
            viaFor.Complete();
            Expect.That(hits.ToArray().All(count => count == 2), $"IJobFor.ScheduleParallel length {length} batch {batch} visits each index once");
            hits.Dispose();
        }
    }

    private static void IndexedJobRunsInOrderOnOneWorker()
    {
        RequireWorkers();
        var order = new NativeArray<int>(40, Allocator.TempJob);
        var threads = new NativeArray<int>(40, Allocator.TempJob);
        var cursor = new NativeArray<int>(1, Allocator.TempJob);
        var handle = new RecordOrderJob { Order = order, Threads = threads, Cursor = cursor }.Schedule(40, default);
        handle.Complete();
        Expect.Sequence(Enumerable.Range(0, 40), order.ToArray(), "IJobFor.Schedule visits the indexes in order");
        Expect.That(threads.ToArray().Distinct().Count() == 1 && threads[0] >= 1, $"one part on one worker, thread {threads[0]}");
        order.Dispose();
        threads.Dispose();
        cursor.Dispose();
    }

    private static void WorkerCountsGiveTheSameResults()
    {
        RequireWorkers();
        var results = new List<int[]>();
        foreach (var count in new[] { JobsUtility.JobWorkerMaximumCount, 1, 0 })
        {
            JobsUtility.JobWorkerCount = count;
            Expect.Equal(count, JobsUtility.JobWorkerCount, "JobWorkerCount after setting it");
            results.Add(Pipeline(count));
        }
        for (var i = 1; i < results.Count; i++) Expect.Sequence(results[0], results[i], $"results with {results.Count - i - 1} workers match the full pool");
        JobsUtility.JobWorkerCount = JobsUtility.JobWorkerMaximumCount + 5;
        Expect.Equal(JobsUtility.JobWorkerMaximumCount, JobsUtility.JobWorkerCount, "a worker count above the maximum is clamped");
        JobsUtility.JobWorkerCount = 0;
        JobsUtility.ResetJobWorkerCount();
        Expect.Equal(JobsUtility.JobWorkerMaximumCount, JobsUtility.JobWorkerCount, "ResetJobWorkerCount restores the maximum");
        Expect.Equal(JobsUtility.JobWorkerMaximumCount + 1, JobsUtility.ThreadIndexCount, "one thread index per worker and one for the main thread");
        Expect.That(!JobsUtility.IsExecutingJob && JobsUtility.ThreadIndex == 0, "the main thread is thread 0 and runs no job");
    }

    /// <summary>fill (parallel-for) then total, double (indexed, parallel) and total again, each after the previous one.
    /// Returns both totals, after checking which thread the first total ran on.</summary>
    private static int[] Pipeline(int workers)
    {
        var data = new NativeArray<int>(257, Allocator.TempJob);
        var sums = new NativeArray<int>(4, Allocator.TempJob);
        var fill = new FillJob { Data = data }.Schedule(data.Length, 5);
        var total = new TotalJob { Data = data, Sums = sums, Slot = 0 }.Schedule(fill);
        Expect.That(workers != 0 || (fill.IsCompleted && total.IsCompleted), "with no workers a job is finished when Schedule returns");
        var doubled = new DoubleJob { Data = data }.ScheduleParallel(data.Length, 16, total);
        var last = new TotalJob { Data = data, Sums = sums, Slot = 1 }.Schedule(doubled);
        last.Complete();
        var result = sums.ToArray();
        Expect.Equal(98688, result[0], "total of the filled array");
        Expect.Equal(197376, result[1], "total of the doubled array");
        if (workers == 0) Expect.That(result[2] == 0 && result[3] == 0, "with no workers jobs run on the scheduling thread, not as workers");
        else Expect.That(result[2] >= 1 && result[2] <= workers && result[3] == 1, $"the job ran on worker thread {result[2]} of {workers}");
        data.Dispose();
        sums.Dispose();
        return [result[0], result[1]];
    }

    private static void CompleteRethrowsTheJobsException()
    {
        var handle = ScheduleOrReport(() => new ThrowingJob { Message = "first" }.Schedule());
        var error = Expect.Catch<InvalidOperationException>(handle.Complete, "Complete");
        Expect.Equal("first", error.Message, "the job's own exception reaches Complete");
        Expect.That(error.StackTrace?.Contains(nameof(ThrowingJob.Execute)) == true, "the original stack trace is kept");
        Expect.Throws<InvalidOperationException>(handle.Complete, "a later Complete throws again");
        Expect.That(handle.IsCompleted, "a failed job is complete");
        var parallel = ScheduleOrReport(() => new ThrowingForJob { Message = "indexed" }.ScheduleParallel(50, 3, default));
        Expect.Equal("indexed", Expect.Catch<InvalidOperationException>(parallel.Complete, "a failing parallel job").Message, "the parallel job's exception");
    }

    private static void AFailedDependencyReachesTheDependent()
    {
        RequireWorkers();
        var counter = new NativeArray<int>(1, Allocator.TempJob);
        var failed = ScheduleOrReport(() => new ThrowingJob { Message = "dependency" }.Schedule());
        var dependent = new CountJob { Counter = counter }.Schedule(failed);
        var combined = JobHandle.CombineDependencies(dependent, default);
        var error = Expect.Catch<InvalidOperationException>(dependent.Complete, "the dependent's Complete");
        Expect.Equal("dependency", error.Message, "the dependency's exception surfaces through the dependent");
        Expect.Equal(1, counter[0], "a job whose dependency failed still runs");
        Expect.Throws<InvalidOperationException>(combined.Complete, "a combined handle carries the failure");
        var later = new CountJob { Counter = counter }.Schedule(failed);
        Expect.Throws<InvalidOperationException>(later.Complete, "a dependency that had already failed");
        Expect.Equal(2, counter[0], "the second dependent ran too");
        counter.Dispose();
    }

    private static JobHandle ScheduleOrReport(Func<JobHandle> schedule)
    {
        try { return schedule(); }
        catch (Exception error)
        {
            throw new InvalidOperationException($"Schedule threw {error.GetType().Name} ({error.Message}) where the handle's Complete should", error);
        }
    }

    private static void UnloadWorldWaitsForPendingJobs()
    {
        RequireWorkers();
        DisunityHost.LoadWorld();
        var (started, release, entering) = (new Gate(), new Gate(), new Gate());
        var running = new Flag();
        var queued = new Flag();
        var releaser = new Thread(() =>
        {
            entering.Wait("UnloadWorld was not called");
            Thread.Sleep(50);
            release.Open();
        });
        releaser.Start();
        try
        {
            var first = new GatedJob { Started = started, Release = release, Done = running }.Schedule();
            new GatedJob { Started = new Gate(), Release = release, Done = queued }.Schedule(first);
            new ThrowingJob { Message = "nobody completes this" }.Schedule();
            started.Wait("the first job did not start");
            entering.Open();
            DisunityHost.UnloadWorld();
            Expect.That(running.IsSet && queued.IsSet, "UnloadWorld returned after the running job and the job queued behind it finished");
        }
        finally
        {
            entering.Open();
            release.Open();
            releaser.Join();
            if (DisunityHost.IsLoaded) DisunityHost.UnloadWorld();
        }
    }

    private static void DisposeWaitsForTheJob()
    {
        RequireWorkers();
        const int Length = 64;
        var data = new NativeArray<long>(Length, Allocator.TempJob);
        for (var i = 0; i < Length; i++) data[i] = 0x1122334455667788L + i;
        var seen = new NativeArray<int>(1, Allocator.TempJob);
        var release = new Gate();
        var reader = new ReadAfterGateJob { Data = data, Seen = seen, Release = release }.Schedule();
        var disposed = data.Dispose(reader);
        Expect.That(!disposed.IsCompleted, "the disposal is a job that waits for the reader");
        Expect.That(!data.IsCreated, "the array can no longer be used by the caller");
        release.Open();
        disposed.Complete();
        Expect.That(disposed.IsCompleted && reader.IsCompleted, "the disposal ran after the reader finished");
        Expect.Equal(Length, seen[0], "the reader found every element intact after it was released, so the memory was not freed under it");
        seen.Dispose();
        var finished = new NativeArray<int>(2, Allocator.TempJob);
        Expect.That(finished.Dispose(default).IsCompleted && !finished.IsCreated, "a completed dependency frees the array at once");
    }

    private static void LowLevelSchedulingModes()
    {
        RequireWorkers();
        var hits = new NativeArray<int>(6, Allocator.TempJob);
        var seen = new NativeArray<int>(2, Allocator.TempJob);
        var reflection = JobsUtility.CreateJobReflectionData(typeof(ProbeData), JobType.ParallelFor, new ProbeFunction(ExecuteProbe));
        var data = new ProbeData { Hits = hits, Seen = seen, Value = 1 };
        var run = new JobsUtility.JobScheduleParameters(UnsafeUtility.AddressOf(ref data), reflection, default, ScheduleMode.Run);
        Expect.That(JobsUtility.Schedule(ref run).IsCompleted && seen[0] == 1 && seen[1] == 0, "ScheduleMode.Run runs on the calling thread before it returns");
        var blocker = new Gate();
        var data2 = new ProbeData { Hits = hits, Seen = seen, Value = 2 };
        var gate = new BlockedWriteJob { Data = new NativeArray<int>(1, Allocator.TempJob), Slot = 0, Value = 1, Release = blocker };
        var dependency = gate.Schedule();
        var single = new JobsUtility.JobScheduleParameters(UnsafeUtility.AddressOf(ref data2), reflection, dependency, ScheduleMode.Single);
        var handle = JobsUtility.Schedule(ref single);
        data2.Value = 99;
        Expect.That(!handle.IsCompleted, "a job with a pending dependency has not run");
        blocker.Open();
        handle.Complete();
        Expect.Equal(2, seen[0], "the job ran on the data as it was when it was scheduled");
        Expect.That(seen[1] >= 1, $"the job ran on worker thread {seen[1]}");
        gate.Data.Dispose();
        DeferredLengthIsReadWhenTheJobRuns(reflection);
        hits.Dispose();
        seen.Dispose();
    }

    private static void DeferredLengthIsReadWhenTheJobRuns(IntPtr reflection)
    {
        var hits = new NativeArray<int>(6, Allocator.TempJob);
        var seen = new NativeArray<int>(2, Allocator.TempJob);
        var list = (byte*)UnsafeUtility.Malloc(16, 8, Allocator.Persistent);
        *(void**)list = hits.GetUnsafePtr();
        *(int*)(list + sizeof(void*)) = 0;
        var blocker = new Gate();
        var gate = new BlockedWriteJob { Data = new NativeArray<int>(1, Allocator.TempJob), Slot = 0, Value = 1, Release = blocker };
        var data = new ProbeData { Hits = hits, Seen = seen, Value = 3 };
        var parameters = new JobsUtility.JobScheduleParameters(UnsafeUtility.AddressOf(ref data), reflection, gate.Schedule(), ScheduleMode.Parallel);
        var handle = JobsUtility.ScheduleParallelForDeferArraySize(ref parameters, 4, &list, null);
        *(int*)(list + sizeof(void*)) = 6;
        blocker.Open();
        handle.Complete();
        Expect.That(hits.ToArray().All(count => count == 1), $"the length stored after scheduling was used: [{string.Join(", ", hits.ToArray())}]");
        gate.Data.Dispose();
        hits.Dispose();
        seen.Dispose();
        UnsafeUtility.Free(list, Allocator.Persistent);
    }

    private struct ProbeData
    {
        public NativeArray<int> Hits;
        public NativeArray<int> Seen;
        public int Value;
    }

    private delegate void ProbeFunction(ref ProbeData data, IntPtr additionalPtr, IntPtr bufferRangePatchData, ref JobRanges ranges, int jobIndex);

    private static void ExecuteProbe(ref ProbeData data, IntPtr additionalPtr, IntPtr bufferRangePatchData, ref JobRanges ranges, int jobIndex)
    {
        data.Seen[0] = data.Value;
        data.Seen[1] = JobsUtility.ThreadIndex;
        while (JobsUtility.GetWorkStealingRange(ref ranges, jobIndex, out var begin, out var end))
            for (var i = begin; i < end; i++) data.Hits[i]++;
    }

    private sealed class Gate
    {
        private readonly ManualResetEventSlim _open = new();
        public void Open() => _open.Set();

        public void Wait(string what)
        {
            if (!_open.Wait(Bound)) throw new TimeoutException($"{what} within {Bound.TotalSeconds:0} s");
        }
    }

    /// <summary>Holds each arriving part until <paramref name="count"/> parts are running together.</summary>
    private sealed class Meeting(int count)
    {
        private readonly Gate _met = new();
        private int _arrived;

        public void Arrive()
        {
            if (Interlocked.Increment(ref _arrived) >= count) _met.Open();
            _met.Wait($"{count} parts did not run together");
        }
    }

    private sealed class Flag
    {
        private volatile bool _set;
        public bool IsSet => _set;
        public void Set() => _set = true;
    }

    private sealed class EventLog
    {
        private readonly List<string> _events = [];
        public void Add(string text) { lock (_events) _events.Add(text); }
        public string[] Snapshot() { lock (_events) return [.. _events]; }
    }

    private struct OverlapJob : IJob
    {
        public int Id;
        public Gate Mine;
        public Gate Other;
        public EventLog Log;

        public void Execute()
        {
            Log.Add($"start {Id}");
            Mine.Open();
            Other.Wait($"job {Id} saw no overlapping job");
            Log.Add($"end {Id}");
        }
    }

    private struct BlockedWriteJob : IJob
    {
        public NativeArray<int> Data;
        public int Slot;
        public int Value;
        public Gate Release;

        public void Execute()
        {
            Release.Wait("a blocked job was not released");
            Data[Slot] = Value;
        }
    }

    private struct CombineSumJob : IJob
    {
        public NativeArray<int> Data;
        public void Execute() => Data[2] = Data[0] * 1000 + Data[1];
    }

    private struct GatedJob : IJob
    {
        public Gate Started;
        public Gate Release;
        public Flag Done;

        public void Execute()
        {
            Started.Open();
            Release.Wait("a gated job was not released");
            Done.Set();
        }
    }

    private struct ReadAfterGateJob : IJob
    {
        public NativeArray<long> Data;
        public NativeArray<int> Seen;
        public Gate Release;

        public void Execute()
        {
            Release.Wait("the reader was not released");
            var intact = 0;
            for (var i = 0; i < Data.Length; i++) intact += Data[i] == 0x1122334455667788L + i ? 1 : 0;
            Seen[0] = intact;
        }
    }

    private struct ThrowingJob : IJob
    {
        public string Message;
        public void Execute() => throw new InvalidOperationException(Message);
    }

    private struct ThrowingForJob : IJobFor
    {
        public string Message;
        public void Execute(int index) => throw new InvalidOperationException(Message);
    }

    private struct IndexedCountJob : IJobParallelFor
    {
        public NativeArray<int> Counter;
        public void Execute(int index) => Counter[index]++;
    }

    private struct CountJob : IJob
    {
        public NativeArray<int> Counter;
        public void Execute() => Counter[0]++;
    }

    private struct HitJob : IJobParallelFor
    {
        public NativeArray<int> Hits;
        public void Execute(int index) => Hits[index]++;
    }

    private struct ForHitJob : IJobFor
    {
        public NativeArray<int> Hits;
        public void Execute(int index) => Hits[index]++;
    }

    private struct RecordOrderJob : IJobFor
    {
        public NativeArray<int> Order;
        public NativeArray<int> Threads;
        public NativeArray<int> Cursor;

        public void Execute(int index)
        {
            Order[Cursor[0]] = index;
            Threads[Cursor[0]] = JobsUtility.ThreadIndex;
            Cursor[0]++;
        }
    }

    private struct FillJob : IJobParallelFor
    {
        public NativeArray<int> Data;
        public void Execute(int index) => Data[index] = index * 3;
    }

    private struct DoubleJob : IJobFor
    {
        public NativeArray<int> Data;
        public void Execute(int index) => Data[index] *= 2;
    }

    private struct TotalJob : IJob
    {
        public NativeArray<int> Data;
        public NativeArray<int> Sums;
        public int Slot;

        public void Execute()
        {
            var total = 0;
            for (var i = 0; i < Data.Length; i++) total += Data[i];
            Sums[Slot] = total;
            if (Slot != 0) return;
            Sums[2] = JobsUtility.ThreadIndex;
            Sums[3] = JobsUtility.IsExecutingJob ? 1 : 0;
        }
    }
}
