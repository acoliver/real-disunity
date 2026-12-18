using System.Collections.Concurrent;
using System.Reflection;
using System.Runtime.CompilerServices;
using Unity.Collections;
using Unity.Jobs.LowLevel.Unsafe;

namespace Unity.Jobs
{
    [JobProducerType(typeof(IJobExtensions))]
    public interface IJob
    {
        void Execute();
    }

    [JobProducerType(typeof(IJobParallelForExtensions))]
    public interface IJobParallelFor
    {
        void Execute(int index);
    }

    [JobProducerType(typeof(IJobForExtensions))]
    public interface IJobFor
    {
        void Execute(int index);
    }

    /// <summary>
    /// A scheduled job. A job runs on a worker thread after the jobs it depends on; <see cref="Complete"/> waits for it and
    /// throws what it threw, as often as it is called. A default handle is a finished job, and with no job workers
    /// (<see cref="JobsUtility.JobWorkerCount"/> of 0) a job runs to completion when it is scheduled. Code may not use a
    /// job's containers between scheduling it and completing it. The handle holds a fence id, not a reference, so a
    /// <c>NativeArray&lt;JobHandle&gt;</c> can hold it.
    /// </summary>
    public struct JobHandle : IEquatable<JobHandle>
    {
        private readonly long _id;

        internal JobHandle(long id) => _id = id;
        internal readonly long Id => _id;

        public readonly bool IsCompleted => JobScheduler.Find(_id) is not { IsDone: false };
        public readonly void Complete() => JobScheduler.Find(_id)?.Complete();
        public static void CompleteAll(ref JobHandle job0, ref JobHandle job1) => JobScheduler.CompleteAll([job0, job1]);
        public static void CompleteAll(ref JobHandle job0, ref JobHandle job1, ref JobHandle job2) => JobScheduler.CompleteAll([job0, job1, job2]);
        public static void CompleteAll(NativeArray<JobHandle> jobs) => JobScheduler.CompleteAll(jobs.AsReadOnlySpan());
        /// <summary>Jobs start when they are scheduled, so there is nothing to flush.</summary>
        public static void ScheduleBatchedJobs() { }
        public static JobHandle CombineDependencies(JobHandle job0, JobHandle job1) => JobScheduler.Combine([job0, job1]);
        public static JobHandle CombineDependencies(JobHandle job0, JobHandle job1, JobHandle job2) => JobScheduler.Combine([job0, job1, job2]);
        public static JobHandle CombineDependencies(NativeArray<JobHandle> jobs) => JobScheduler.Combine(jobs.AsReadOnlySpan());

        public static JobHandle CombineDependencies(NativeSlice<JobHandle> jobs)
        {
            var handles = new JobHandle[jobs.Length];
            for (var i = 0; i < handles.Length; i++) handles[i] = jobs[i];
            return JobScheduler.Combine(handles);
        }

        public static bool CheckFenceIsDependencyOrDidSyncFence(JobHandle jobHandle, JobHandle dependsOn) => true;
        public readonly bool Equals(JobHandle other) => _id == other._id;
        public override readonly bool Equals(object? obj) => obj is JobHandle other && Equals(other);
        public override readonly int GetHashCode() => _id.GetHashCode();
        public static bool operator ==(JobHandle a, JobHandle b) => a.Equals(b);
        public static bool operator !=(JobHandle a, JobHandle b) => !a.Equals(b);
    }

    public static class IJobExtensions
    {
        public static void EarlyJobInit<T>() where T : struct, IJob { }
        public static JobHandle Schedule<T>(this T jobData, JobHandle dependsOn = default) where T : struct, IJob => ScheduleByRef(ref jobData, dependsOn);
        public static void Run<T>(this T jobData) where T : struct, IJob => RunByRef(ref jobData);

        /// <summary>Schedules the job as one part on a worker. It runs on a copy of the data taken now.</summary>
        public static JobHandle ScheduleByRef<T>(ref this T jobData, JobHandle dependsOn = default) where T : struct, IJob
        {
            var snapshot = jobData;
            return JobScheduler.Schedule(dependsOn, () =>
            {
                var copy = snapshot;
                copy.Execute();
            });
        }

        /// <summary>Runs a copy of the job on this thread, as Unity runs a job on its own copy of the data.</summary>
        public static JobHandle RunByRef<T>(ref this T jobData) where T : struct, IJob
        {
            var copy = jobData;
            copy.Execute();
            return default;
        }
    }

    public static class IJobParallelForExtensions
    {
        public static void EarlyJobInit<T>() where T : struct, IJobParallelFor { }

        public static JobHandle Schedule<T>(this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelFor => ScheduleByRef(ref jobData, arrayLength, innerloopBatchCount, dependsOn);

        /// <summary>Splits the indexes into batches of <paramref name="innerloopBatchCount"/> that parts on the workers take in
        /// turn, each part on its own copy of the job taken now.</summary>
        public static JobHandle ScheduleByRef<T>(ref this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelFor
        {
            var snapshot = jobData;
            return JobScheduler.ScheduleParallelFor(dependsOn, arrayLength, innerloopBatchCount, () =>
            {
                var copy = snapshot;
                return index => copy.Execute(index);
            });
        }

        public static void Run<T>(this T jobData, int arrayLength) where T : struct, IJobParallelFor => RunByRef(ref jobData, arrayLength);

        public static JobHandle RunByRef<T>(ref this T jobData, int arrayLength) where T : struct, IJobParallelFor
        {
            var copy = jobData;
            for (var i = 0; i < arrayLength; i++) copy.Execute(i);
            return default;
        }
    }

    public static class IJobForExtensions
    {
        public static void EarlyJobInit<T>() where T : struct, IJobFor { }
        public static void Run<T>(this T jobData, int arrayLength) where T : struct, IJobFor => RunByRef(ref jobData, arrayLength);

        public static JobHandle Schedule<T>(this T jobData, int arrayLength, JobHandle dependency) where T : struct, IJobFor =>
            ScheduleByRef(ref jobData, arrayLength, dependency);

        public static JobHandle ScheduleParallel<T>(this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependency)
            where T : struct, IJobFor => ScheduleParallelByRef(ref jobData, arrayLength, innerloopBatchCount, dependency);

        /// <summary>Schedules the indexes as one part on a worker, which visits them in order.</summary>
        public static JobHandle ScheduleByRef<T>(ref this T jobData, int arrayLength, JobHandle dependency) where T : struct, IJobFor
        {
            if (arrayLength <= 0) return dependency;
            var snapshot = jobData;
            return JobScheduler.Schedule(dependency, () =>
            {
                var copy = snapshot;
                for (var i = 0; i < arrayLength; i++) copy.Execute(i);
            });
        }

        public static JobHandle ScheduleParallelByRef<T>(ref this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependency)
            where T : struct, IJobFor
        {
            var snapshot = jobData;
            return JobScheduler.ScheduleParallelFor(dependency, arrayLength, innerloopBatchCount, () =>
            {
                var copy = snapshot;
                return index => copy.Execute(index);
            });
        }

        public static JobHandle RunByRef<T>(ref this T jobData, int arrayLength) where T : struct, IJobFor
        {
            var copy = jobData;
            for (var i = 0; i < arrayLength; i++) copy.Execute(i);
            return default;
        }
    }
}

namespace Unity.Jobs.LowLevel.Unsafe
{
    public enum JobType
    {
        Single = 0,
        ParallelFor = 1,
    }

    public enum ScheduleMode
    {
        Run = 0,
        Batched = 1,
        Parallel = 1,
        Single = 2,
    }

    [AttributeUsage(AttributeTargets.Interface)]
    public sealed class JobProducerTypeAttribute(Type producerType) : Attribute
    {
        public Type ProducerType { get; } = producerType;
    }

    /// <summary>The iterations a job runs. <c>Next</c> is the first iteration not yet handed out.</summary>
    public struct JobRanges
    {
        internal int BatchSize;
        internal int NumJobs;
        public int TotalIterationCount;
        internal int Next;
    }

    /// <summary>
    /// The job system's low-level entry points for job producers. A producer registers the
    /// delegate that runs its jobs, Unity's <c>ExecuteJobFunction(ref T data, IntPtr
    /// additionalPtr, IntPtr bufferRangePatchData, ref JobRanges ranges, int jobIndex)</c>, and
    /// schedules a pointer to the job's data. A job takes a copy of the data when it is
    /// scheduled and runs as one job that takes every batch of iterations, on the
    /// scheduling thread for <see cref="ScheduleMode.Run"/> and on a worker otherwise.
    /// </summary>
    public static unsafe class JobsUtility
    {
        public const int MaxJobThreadCount = 128;
        public const int CacheLineSize = 64;

        public struct JobScheduleParameters
        {
            public JobHandle Dependency;
            public int ScheduleMode;
            public IntPtr ReflectionData;
            public IntPtr JobDataPtr;

            public JobScheduleParameters(void* i_jobData, IntPtr i_reflectionData, JobHandle i_dependency, ScheduleMode i_scheduleMode)
            {
                Dependency = i_dependency;
                JobDataPtr = (IntPtr)i_jobData;
                ReflectionData = i_reflectionData;
                ScheduleMode = (int)i_scheduleMode;
            }
        }

        private static readonly ConcurrentDictionary<IntPtr, Delegate> Reflection = new();
        private static readonly ConcurrentDictionary<Type, MethodInfo> Readers = new();
        private static long _nextReflection;

        public static bool IsExecutingJob => JobWorkers.IsExecuting;
        public static bool JobDebuggerEnabled { get; set; }
        public static bool JobCompilerEnabled { get; set; } = true;
        public static int JobWorkerMaximumCount => JobWorkers.Maximum;

        /// <summary>The workers jobs may use, from 0 to <see cref="JobWorkerMaximumCount"/>; a value outside that is clamped.
        /// With 0 every job runs on the scheduling thread when it is scheduled.</summary>
        public static int JobWorkerCount { get => JobWorkers.Count; set => JobWorkers.Count = value; }

        /// <summary>0 on the main thread and 1 to <see cref="JobWorkerMaximumCount"/> on a worker.</summary>
        public static int ThreadIndex => JobWorkers.ThreadIndex;
        public static int ThreadIndexCount => JobWorkers.Maximum + 1;
        public static void ResetJobWorkerCount() => JobWorkers.Count = JobWorkers.Maximum;

        public static IntPtr CreateJobReflectionData(Type type, JobType jobType, object managedJobFunction0, object? managedJobFunction1 = null, object? managedJobFunction2 = null) =>
            Register(managedJobFunction0);

        public static IntPtr CreateJobReflectionData(Type type, object managedJobFunction0, object? managedJobFunction1 = null, object? managedJobFunction2 = null) =>
            Register(managedJobFunction0);

        public static IntPtr CreateJobReflectionData(Type wrapperJobType, Type userJobType, JobType jobType, object managedJobFunction0) =>
            Register(managedJobFunction0);

        public static IntPtr CreateJobReflectionData(Type wrapperJobType, Type userJobType, object managedJobFunction0) =>
            Register(managedJobFunction0);

        private static IntPtr Register(object function)
        {
            var execute = function as Delegate ?? throw new ArgumentException("a job's execute function must be a delegate", nameof(function));
            var id = (IntPtr)Interlocked.Increment(ref _nextReflection);
            Reflection[id] = execute;
            return id;
        }

        public static JobHandle Schedule(ref JobScheduleParameters parameters) => Launch(parameters, () => 1, 1);

        public static JobHandle ScheduleParallelFor(ref JobScheduleParameters parameters, int arrayLength, int innerloopBatchCount) =>
            Launch(parameters, () => arrayLength, innerloopBatchCount);

        /// <summary>A parallel-for over a list's length when the job runs, after its dependency: <paramref name="listData"/>
        /// points at the list's <c>UnsafeList</c> pointer, whose length follows its buffer pointer. The list stays valid
        /// until the job has run.</summary>
        public static JobHandle ScheduleParallelForDeferArraySize(ref JobScheduleParameters parameters, int innerloopBatchCount, void* listData, void* listDataAtomicSafetyHandle)
        {
            var list = (IntPtr)listData;
            return Launch(parameters, () => ReadListLength(list), innerloopBatchCount);
        }

        public static bool GetWorkStealingRange(ref JobRanges ranges, int jobIndex, out int beginIndex, out int endIndex)
        {
            beginIndex = ranges.Next;
            endIndex = Math.Min(ranges.TotalIterationCount, beginIndex + Math.Max(ranges.BatchSize, 1));
            if (beginIndex >= ranges.TotalIterationCount) return false;
            ranges.Next = endIndex;
            return true;
        }

        public static void GetJobRange(ref JobRanges ranges, int jobIndex, out int beginIndex, out int endIndex)
        {
            beginIndex = 0;
            endIndex = ranges.TotalIterationCount;
        }

        /// <summary>
        /// Takes the job's data now, since the caller's memory may be gone when the job runs, then runs the job as one part:
        /// at once on this thread for <see cref="ScheduleMode.Run"/>, otherwise on a worker after its dependency. The length
        /// is read when the job starts.
        /// </summary>
        private static JobHandle Launch(JobScheduleParameters parameters, Func<int> length, int batchSize)
        {
            var (execute, job) = Prepare(parameters);
            void Body() => Invoke(execute, job, length(), batchSize);
            return parameters.ScheduleMode == (int)ScheduleMode.Run
                ? JobScheduler.RunNow(parameters.Dependency, Body)
                : JobScheduler.Schedule(parameters.Dependency, Body);
        }

        private static (Delegate Execute, object Job) Prepare(JobScheduleParameters parameters)
        {
            if (!Reflection.TryGetValue(parameters.ReflectionData, out var execute))
                throw new InvalidOperationException("the job's reflection data was not created by JobsUtility.CreateJobReflectionData");
            var data = execute.Method.GetParameters()[0].ParameterType.GetElementType()!;
            var reader = Readers.GetOrAdd(data, type => typeof(JobsUtility).GetMethod(nameof(ReadJob), BindingFlags.NonPublic | BindingFlags.Static)!
                .MakeGenericMethod(type));
            return (execute, reader.Invoke(null, [parameters.JobDataPtr])!);
        }

        private static void Invoke(Delegate execute, object job, int length, int batchSize)
        {
            var ranges = new JobRanges { BatchSize = batchSize, NumJobs = 1, TotalIterationCount = length };
            try { execute.DynamicInvoke(job, IntPtr.Zero, IntPtr.Zero, ranges, 0); }
            catch (TargetInvocationException error) when (error.InnerException is { } inner)
            {
                System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(inner).Throw();
            }
        }

        private static int ReadListLength(IntPtr listData)
        {
            var list = *(byte**)listData;
            return *(int*)(list + sizeof(void*));
        }

        /// <summary>A copy of the job's data, which the job runs on, as Unity copies it when scheduling.</summary>
        private static object ReadJob<T>(IntPtr data) => System.Runtime.CompilerServices.Unsafe.Read<T>((void*)data)!;
    }
}

namespace Unity.Burst.LowLevel
{
    /// <summary>
    /// The native side of the Burst compiler. A player ships Burst-compiled code as a native
    /// library for its platform; the engine loads none, so Burst reports itself uninitialized
    /// and runs Burst functions and jobs as managed code.
    /// </summary>
    public static unsafe class BurstCompilerService
    {
        public enum BurstLogType
        {
            Info = 0,
            Warning = 1,
            Error = 2,
        }

        private static uint _executionMode;

        public static bool IsInitialized => false;
        public static bool LoadBurstLibrary(string fullPathToLibBurstGenerated) => false;
        public static void SetCurrentExecutionMode(uint environment) => _executionMode = environment;
        public static uint GetCurrentExecutionMode() => _executionMode;
        public static string GetMethodSignature(MethodInfo method) => method.ToString() ?? "";
        public static string GetDisassembly(MethodInfo m, string compilerOptions) => "";
        public static int CompileAsyncDelegateMethod(object delegateMethod, string compilerOptions) => -1;
        public static void* GetAsyncCompiledAsyncDelegateMethod(int userID) => null;

        private static readonly object SharedLock = new();
        private static readonly Dictionary<UnityEngine.Hash128, (IntPtr Block, uint Size, uint Alignment)> Shared = new();

        /// <summary>
        /// The memory a shared static lives in: a block of <paramref name="sizeOf"/> bytes at <paramref name="alignment"/>,
        /// zeroed when it is made and kept for the life of the process. The same key gives the same block, so every reader of
        /// one shared static sees one value. A key asked again for more bytes or a wider alignment than its block has is
        /// refused, since the block cannot grow under readers that hold it.
        /// </summary>
        /// <exception cref="ArgumentException">The alignment is not a power of two.</exception>
        /// <exception cref="InvalidOperationException">The key's block is smaller or less aligned than asked.</exception>
        public static void* GetOrCreateSharedMemory(ref UnityEngine.Hash128 key, uint sizeOf, uint alignment)
        {
            var align = Math.Max(alignment, 1u);
            if (!uint.IsPow2(align)) throw new ArgumentException($"the alignment {alignment} is not a power of two", nameof(alignment));
            lock (SharedLock)
            {
                if (Shared.TryGetValue(key, out var held))
                {
                    if (sizeOf > held.Size || align > held.Alignment)
                        throw new InvalidOperationException(
                            $"the shared memory for {key} holds {held.Size} bytes at alignment {held.Alignment}, not {sizeOf} at {align}");
                    return (void*)held.Block;
                }
                var size = Math.Max(sizeOf, 1u);
                var block = System.Runtime.InteropServices.NativeMemory.AlignedAlloc(size, align);
                System.Runtime.InteropServices.NativeMemory.Clear(block, size);
                Shared[key] = ((IntPtr)block, sizeOf, align);
                return block;
            }
        }

        public static void Log(void* userData, BurstLogType logType, byte* message, byte* filename, int lineNumber) =>
            Write(logType, message);

        public static void RuntimeLog(void* userData, BurstLogType logType, byte* message, byte* filename, int lineNumber) =>
            Write(logType, message);

        private static void Write(BurstLogType logType, byte* message)
        {
            var text = System.Runtime.InteropServices.Marshal.PtrToStringUTF8((IntPtr)message) ?? "";
            switch (logType)
            {
                case BurstLogType.Error: UnityEngine.Debug.LogError(text); break;
                case BurstLogType.Warning: UnityEngine.Debug.LogWarning(text); break;
                default: UnityEngine.Debug.Log(text); break;
            }
        }
    }
}
