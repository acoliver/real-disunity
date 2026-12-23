using System.Globalization;
using System.Text;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;
using static GraphicsTestSupport;

/// <summary>Global vector and matrix arrays through the public API: what the world's global state and its ordered offscreen
/// work receive, read back from the native snapshot and the work detail the way a host reads them.</summary>
internal static unsafe class GlobalArrayTests
{
    [ManagedTest("GlobalArrayTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 147)]
    public static void Run()
    {
        GraphicsSnapshotFixture.LoadWorld();
        try
        {
            StaticArraysReachTheWorldInElementOrder();
            Console.WriteLine("PASS: Shader.SetGlobalVectorArray and SetGlobalMatrixArray send every element to the world's global state, matrices column by column");
            StaticArraysAreCopiedAndRefusedWithoutChange();
            Console.WriteLine("PASS: a static array is copied at the call, and a null, empty, oversized, non-finite or badly named one throws and changes nothing");
            FloatArraysNameThemselves();
            Console.WriteLine("PASS: Shader.SetGlobalFloatArray and CommandBuffer.SetGlobalFloatArray throw NotSupportedException naming the member");
            EveryCommandBufferOverloadRecordsInOrder();
            Console.WriteLine("PASS: all eight CommandBuffer vector and matrix array overloads set the global state, and the world orders one record for each name in front of the next record, once per execution");
            RecordedArraysAreSnapshotsOfTheCall();
            Console.WriteLine("PASS: a recorded array is a copy: later changes to the array or list, Clear, re-recording and Release do not change what is sent");
            ContextDefersArraysUntilSubmit();
            Console.WriteLine("PASS: a context holds recorded arrays until Submit and sends the same records as Graphics.ExecuteCommandBuffer");
            CommandBufferRefusesBadArraysBeforeRecording();
            Console.WriteLine("PASS: a bad name, id, array or component throws at the call and records nothing; a released buffer throws first");
            StaticArraysRefuseAnUnregisteredId();
            Console.WriteLine("PASS: a static array under an id no name was registered for throws ArgumentException and neither reaches the world nor is stored");
        }
        finally
        {
            GraphicsSnapshotFixture.UnloadWorld();
        }
        NativeRefusalLeavesNoManagedCopy();
        Console.WriteLine("PASS: a native refusal of a valid static array (the world's list of that kind is full at 1024 names) throws a capacity error and leaves the stored vectors and matrices and the world as they were");
        ArraysSetBeforeLoadAreSentWhenTheWorldLoads();
        Console.WriteLine("PASS: arrays set while no world is loaded are sent to the global state at load and again at reload, materials send none, and an unregistered id is refused with and without a world and never stored or sent");
    }

    private static readonly System.Globalization.CultureInfo Invariant = CultureInfo.InvariantCulture;

    private static Vector4[] Vectors(int count, float baseValue) =>
        Enumerable.Range(0, count).Select(i => new Vector4(baseValue + i, baseValue + i + 0.25f, -baseValue - i, 1f)).ToArray();

    /// <summary>A matrix whose element (row, column) is <c>base + 10 * row + column</c>, so row-major and column-major order differ in every position.</summary>
    private static Matrix4x4 Matrix(float baseValue)
    {
        var matrix = new Matrix4x4();
        for (var row = 0; row < 4; row++)
            for (var column = 0; column < 4; column++) matrix[row, column] = baseValue + 10 * row + column;
        return matrix;
    }

    private static Matrix4x4[] Matrices(int count, float baseValue) => Enumerable.Range(0, count).Select(i => Matrix(baseValue + 100 * i)).ToArray();

    private static float[] Floats(Vector4 v) => [v.x, v.y, v.z, v.w];

    /// <summary>The sixteen floats of a matrix in the order the world holds them: element <c>column * 4 + row</c>.</summary>
    private static float[] Columns(Matrix4x4 m)
    {
        var values = new float[16];
        for (var column = 0; column < 4; column++)
            for (var row = 0; row < 4; row++) values[column * 4 + row] = m[row, column];
        return values;
    }

    private static string Element(float[] floats) => "(" + string.Join(" ", floats.Select(f => f.ToString("R", Invariant))) + ")";

    private static string VectorLine(string name, Vector4[] values) => $"SetGlobal {name}=vectors [{values.Length}] {string.Join(" ", values.Select(v => Element(Floats(v))))}";

    private static string MatrixLine(string name, Matrix4x4[] values) => $"SetGlobal {name}=matrices [{values.Length}] {string.Join(" ", values.Select(m => Element(Columns(m))))}";

    /// <summary>Records a command so the frame has work, which makes the next snapshot carry the global state.</summary>
    private static void Trigger() => GraphicsProbe.AppendMarker();

    /// <summary>Ends the take the global writes so far belong to. The world orders a direct write among the take's records and
    /// replays the take from the state before its first write, so a check of the global state alone settles first and the next take
    /// starts from a state that holds the values; the ordered copies are checked on their own.</summary>
    private static void Settle() => GraphicsProbe.Take();

    private static void StaticArraysReachTheWorldInElementOrder()
    {
        var vectors = Vectors(3, 1f);
        var matrices = Matrices(2, 1f);
        Shader.SetGlobalVectorArray("_GaVec", vectors);
        Shader.SetGlobalMatrixArray("_GaMat", matrices);
        Trigger();
        CaptureAndCheck("static-arrays");
        Ensure(Shader.GetGlobalVectorArray("_GaVec")!.SequenceEqual(vectors) && Shader.GetGlobalMatrixArray("_GaMat")!.SequenceEqual(matrices), "the arrays read back");

        var replacement = Vectors(1, 50f);
        Shader.SetGlobalVectorArray(Shader.PropertyToID("_GaVec"), new List<Vector4>(replacement));
        Settle();
        Trigger();
        CaptureAndCheck("shorter-array");
    }

    private static void StaticArraysAreCopiedAndRefusedWithoutChange()
    {
        var vectors = Vectors(2, 7f);
        var matrices = Matrices(2, 7f);
        Shader.SetGlobalVectorArray("_GaCopyVec", vectors);
        Shader.SetGlobalMatrixArray("_GaCopyMat", new List<Matrix4x4>(matrices));
        var (expectedVectors, expectedMatrices) = ((Vector4[])vectors.Clone(), (Matrix4x4[])matrices.Clone());
        vectors[0] = Vector4.zero;
        matrices[1] = Matrix4x4.zero;
        Shader.GetGlobalVectorArray("_GaCopyVec")![1] = Vector4.zero;
        Settle();
        Trigger();
        CaptureAndCheck("copied-arrays");
        Ensure(Shader.GetGlobalVectorArray("_GaCopyVec")!.SequenceEqual(expectedVectors), "the stored copy is unchanged by the source and by a read");

        var bad = new (string What, Action Call, Type Error)[]
        {
            ("null vectors", () => Shader.SetGlobalVectorArray("_GaCopyVec", (Vector4[])null!), typeof(ArgumentNullException)),
            ("null matrix list", () => Shader.SetGlobalMatrixArray("_GaCopyMat", (List<Matrix4x4>)null!), typeof(ArgumentNullException)),
            ("empty vectors", () => Shader.SetGlobalVectorArray("_GaCopyVec", Array.Empty<Vector4>()), typeof(ArgumentException)),
            ("1024 matrices", () => Shader.SetGlobalMatrixArray("_GaCopyMat", new Matrix4x4[1024]), typeof(ArgumentException)),
            ("a NaN vector", () => Shader.SetGlobalVectorArray("_GaCopyVec", new[] { Vector4.one, new Vector4(0, 0, 0, float.NaN) }), typeof(ArgumentException)),
            ("an infinite matrix", () => Shader.SetGlobalMatrixArray("_GaCopyMat", new[] { WithElement(float.NegativeInfinity) }), typeof(ArgumentException)),
            ("a name of 257 bytes", () => Shader.SetGlobalVectorArray(new string('n', 257), Vectors(1, 1f)), typeof(ArgumentException)),
            ("a name of 129 two-byte characters", () => Shader.SetGlobalMatrixArray(new string('\u00e9', 129), Matrices(1, 1f)), typeof(ArgumentException)),
        };
        foreach (var (what, call, error) in bad)
        {
            var thrown = Catch(call, what);
            Ensure(thrown.GetType() == error, $"{what}: expected {error.Name}, got {thrown.GetType().Name}");
        }
        Shader.SetGlobalVectorArray("_GaMax", Vectors(1023, 1f));
        Shader.SetGlobalMatrixArray(new string('n', 256), Matrices(1, 1f));
        Settle();
        Trigger();
        CaptureAndCheck("validated-arrays");
    }

    private static Matrix4x4 WithElement(float value)
    {
        var matrix = Matrix4x4.identity;
        matrix[2, 3] = value;
        return matrix;
    }

    private static Exception Catch(Action call, string what)
    {
        try { call(); }
        catch (Exception error) { return error; }
        throw new InvalidOperationException($"{what}: nothing was thrown");
    }

    private static void FloatArraysNameThemselves()
    {
        var id = Shader.PropertyToID("_GaFloats");
        var calls = new (string Member, Action Call)[]
        {
            ("SetGlobalFloatArray", () => Shader.SetGlobalFloatArray("_GaFloats", new[] { 1f })),
            ("SetGlobalFloatArray", () => Shader.SetGlobalFloatArray("_GaFloats", new List<float> { 1f })),
            ("SetGlobalFloatArray", () => Shader.SetGlobalFloatArray(id, new[] { 1f })),
            ("SetGlobalFloatArray", () => Shader.SetGlobalFloatArray(id, new List<float> { 1f })),
        };
        foreach (var (member, call) in calls)
            Throws<NotSupportedException>(call, $"Shader.{member}", $"Shader.{member}", "float arrays are not supported");
        Ensure(Shader.GetGlobalFloatArray("_GaFloats") == null, "a refused float array stores nothing");
        var buffer = new CommandBuffer();
        Throws<NotSupportedException>(() => buffer.SetGlobalFloatArray("_GaFloats", new[] { 1f }), "CommandBuffer float array", "CommandBuffer.SetGlobalFloatArray");
        Ensure(buffer.commandCount == 0, "the refused float array recorded nothing");
        buffer.Release();
    }

    private static CommandBuffer RecordEveryOverload(Vector4[] vectors, Matrix4x4[] matrices)
    {
        var buffer = new CommandBuffer();
        var (vectorId, matrixId) = (Shader.PropertyToID("_GaCbVecId"), Shader.PropertyToID("_GaCbMatId"));
        buffer.SetGlobalVectorArray("_GaCbVec", vectors);
        buffer.SetGlobalVectorArray("_GaCbVecList", new List<Vector4>(vectors));
        buffer.SetGlobalVectorArray(vectorId, vectors);
        buffer.SetGlobalVectorArray(vectorId, new List<Vector4>(vectors.Take(1)));
        buffer.SetGlobalMatrixArray("_GaCbMat", matrices);
        buffer.SetGlobalMatrixArray("_GaCbMatList", new List<Matrix4x4>(matrices));
        buffer.SetGlobalMatrixArray(matrixId, matrices);
        buffer.SetGlobalMatrixArray(matrixId, new List<Matrix4x4>(matrices.Take(1)));
        return buffer;
    }

    /// <summary>What the world orders in front of the next record after <see cref="RecordEveryOverload"/> ran: one record for each
    /// name, with the last array set under it, the vectors before the matrices and each kind by name.</summary>
    private static string[] ExpectedLines(Vector4[] vectors, Matrix4x4[] matrices) =>
    [
        VectorLine("_GaCbVec", vectors), VectorLine("_GaCbVecId", vectors.Take(1).ToArray()), VectorLine("_GaCbVecList", vectors),
        MatrixLine("_GaCbMat", matrices), MatrixLine("_GaCbMatId", matrices.Take(1).ToArray()), MatrixLine("_GaCbMatList", matrices),
    ];

    private static void EveryCommandBufferOverloadRecordsInOrder()
    {
        var (vectors, matrices) = (Vectors(3, 2f), Matrices(2, 2f));
        var expected = ExpectedLines(vectors, matrices);
        GraphicsProbe.Take();
        var buffer = RecordEveryOverload(vectors, matrices);
        Ensure(buffer.commandCount == 8 && GraphicsProbe.Take().Length == 0, "recording sends the world nothing");
        Ensure(Shader.GetGlobalVectorArray("_GaCbVec") == null, "recording sets no global");
        Graphics.ExecuteCommandBuffer(buffer);
        var first = GraphicsProbe.TakeOrdered();
        Ensure(first.SequenceEqual(expected), $"the world received:\n{string.Join("\n", first)}\nexpected:\n{string.Join("\n", expected)}");
        Graphics.ExecuteCommandBuffer(buffer);
        Ensure(GraphicsProbe.TakeOrdered().SequenceEqual(expected), "executing an unchanged buffer again delivers the same records again");

        Ensure(Shader.GetGlobalVectorArray("_GaCbVec")!.SequenceEqual(vectors) && Shader.GetGlobalMatrixArray("_GaCbMat")!.SequenceEqual(matrices), "a command buffer array is a managed global once the buffer ran");
        Ensure(Shader.GetGlobalVectorArray("_GaCbVecId")!.Length == 1 && Shader.GetGlobalMatrixArray("_GaCbMatId")!.Length == 1, "the last array set under a name is the one held");
        Graphics.ExecuteCommandBuffer(buffer);
        GraphicsProbe.AppendMarker();
        CaptureAndCheck("command-arrays");
        buffer.Release();
    }

    private static void RecordedArraysAreSnapshotsOfTheCall()
    {
        var (vectors, matrices) = (Vectors(2, 3f), Matrices(2, 3f));
        var (heldVectors, heldMatrices) = ((Vector4[])vectors.Clone(), (Matrix4x4[])matrices.Clone());
        var vectorList = new List<Vector4>(vectors);
        var buffer = new CommandBuffer();
        buffer.SetGlobalVectorArray("_GaSnapVec", vectors);
        buffer.SetGlobalVectorArray("_GaSnapList", vectorList);
        buffer.SetGlobalMatrixArray("_GaSnapMat", matrices);
        vectors[0] = Vector4.zero;
        vectorList.Clear();
        matrices[0] = Matrix4x4.zero;
        GraphicsProbe.Take();
        Graphics.ExecuteCommandBuffer(buffer);
        var sent = GraphicsProbe.TakeOrdered();
        Ensure(sent.SequenceEqual([VectorLine("_GaSnapList", heldVectors), VectorLine("_GaSnapVec", heldVectors), MatrixLine("_GaSnapMat", heldMatrices)]),
            $"the call's values were sent:\n{string.Join("\n", sent)}");

        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(buffer);
        buffer.Clear();
        buffer.SetGlobalVectorArray("_GaSnapVec", Vectors(1, 99f));
        buffer.Release();
        context.Submit();
        var queued = GraphicsProbe.TakeOrdered();
        Ensure(queued.SequenceEqual(sent), $"commands queued before Clear, a new record and Release are still sent as they were:\n{string.Join("\n", queued)}");
    }

    private static void ContextDefersArraysUntilSubmit()
    {
        var (vectors, matrices) = (Vectors(2, 4f), Matrices(1, 4f));
        var buffer = RecordEveryOverload(vectors, matrices);
        new ScriptableRenderContext().Submit();
        GraphicsProbe.Take();
        Graphics.ExecuteCommandBuffer(buffer);
        var direct = GraphicsProbe.TakeOrdered();
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(buffer);
        Ensure(ScriptableRenderContext.PendingCount == 8 && GraphicsProbe.Take().Length == 0, "the context holds all eight array commands until Submit");
        context.Submit();
        Ensure(GraphicsProbe.TakeOrdered().SequenceEqual(direct) && direct.Length == 6, "Submit sends the same records as Graphics.ExecuteCommandBuffer: one for each of the six names");
        buffer.Release();
    }

    private static void CommandBufferRefusesBadArraysBeforeRecording()
    {
        var buffer = new CommandBuffer();
        var unregistered = int.MinValue + 17;
        var tooLong = new string('n', 257);
        var bad = new (string What, Type Error, Action Call)[]
        {
            ("a null vector array", typeof(ArgumentNullException), () => buffer.SetGlobalVectorArray("_GaBad", (Vector4[])null!)),
            ("a null matrix list", typeof(ArgumentNullException), () => buffer.SetGlobalMatrixArray("_GaBad", (List<Matrix4x4>)null!)),
            ("a null name", typeof(ArgumentNullException), () => buffer.SetGlobalVectorArray((string)null!, Vectors(1, 1f))),
            ("an empty name", typeof(ArgumentException), () => buffer.SetGlobalMatrixArray("", Matrices(1, 1f))),
            ("a name of 257 bytes", typeof(ArgumentException), () => buffer.SetGlobalVectorArray(tooLong, Vectors(1, 1f))),
            ("an unregistered id", typeof(ArgumentException), () => buffer.SetGlobalMatrixArray(unregistered, Matrices(1, 1f))),
            ("an unregistered id with vectors", typeof(ArgumentException), () => buffer.SetGlobalVectorArray(unregistered, new List<Vector4>(Vectors(1, 1f)))),
            ("an empty vector array", typeof(ArgumentException), () => buffer.SetGlobalVectorArray("_GaBad", Array.Empty<Vector4>())),
            ("an empty matrix list", typeof(ArgumentException), () => buffer.SetGlobalMatrixArray("_GaBad", new List<Matrix4x4>())),
            ("1024 vectors", typeof(ArgumentException), () => buffer.SetGlobalVectorArray("_GaBad", new Vector4[1024])),
            ("1024 matrices in a list", typeof(ArgumentException), () => buffer.SetGlobalMatrixArray("_GaBad", new List<Matrix4x4>(new Matrix4x4[1024]))),
            ("a NaN vector component", typeof(ArgumentException), () => buffer.SetGlobalVectorArray("_GaBad", new[] { new Vector4(float.NaN, 0, 0, 0) })),
            ("an infinite matrix component", typeof(ArgumentException), () => buffer.SetGlobalMatrixArray("_GaBad", new[] { WithElement(float.PositiveInfinity) })),
        };
        foreach (var (what, error, call) in bad)
        {
            var thrown = Catch(call, what);
            Ensure(thrown.GetType() == error, $"{what}: expected {error.Name}, got {thrown.GetType().Name}: {thrown.Message}");
        }
        Ensure(buffer.commandCount == 0, "no refused call recorded anything");
        buffer.SetGlobalVectorArray("_GaBad", Vectors(1023, 1f));
        buffer.SetGlobalMatrixArray(new string('n', 256), Matrices(1023, 1f));
        Ensure(buffer.commandCount == 2, "1023 elements and a 256-byte name are recorded");

        buffer.Release();
        foreach (var (what, _, call) in bad)
            Throws<ObjectDisposedException>(call, $"{what} on a released buffer", "CommandBuffer");
    }

    /// <summary>An id no name was registered for; <see cref="RefuseUnregisteredId"/> checks that it stays so.</summary>
    private const int UnregisteredId = int.MinValue + 29;

    /// <summary>The most names the world's global state holds of one array kind.</summary>
    private const int MaxNativeNames = 1024;

    /// <summary>What the world says when a list of one kind is full.</summary>
    private const string CapacityRefusal = "a set of properties holds at most 1024 values of one kind";

    /// <summary>A stored vector array and matrix array, by name, that a refusal must leave as they were.</summary>
    private sealed record Sentinels(string VectorName, Vector4[] VectorValues, string MatrixName, Matrix4x4[] MatrixValues);

    private static void StaticArraysRefuseAnUnregisteredId()
    {
        var (vectors, matrices) = (Vectors(2, 12f), Matrices(2, 12f));
        Shader.SetGlobalVectorArray("_GaUnregVec", vectors);
        Shader.SetGlobalMatrixArray("_GaUnregMat", matrices);
        var held = new Sentinels("_GaUnregVec", vectors, "_GaUnregMat", matrices);
        CaptureState("unregistered-sentinels");
        GraphicsSnapshotFixture.Check("remember");
        RefuseUnregisteredId("a loaded world");
        SentinelsAreUnchanged(held, "a loaded world");
    }

    /// <summary>Calls all four static array setters with valid values under an id no name was registered for. Each must throw
    /// <see cref="ArgumentException"/>, and nothing may be stored under the id, in the managed store or through its getters.</summary>
    private static void RefuseUnregisteredId(string stage)
    {
        Ensure(Shader.PropertyName(UnregisteredId) is null, $"{stage}: the id the refusals use has a registered name");
        var (vectors, matrices) = (Vectors(2, 11f), Matrices(2, 11f));
        var calls = new (string What, Action Call)[]
        {
            ("vector array", () => Shader.SetGlobalVectorArray(UnregisteredId, vectors)),
            ("vector list", () => Shader.SetGlobalVectorArray(UnregisteredId, new List<Vector4>(vectors))),
            ("matrix array", () => Shader.SetGlobalMatrixArray(UnregisteredId, matrices)),
            ("matrix list", () => Shader.SetGlobalMatrixArray(UnregisteredId, new List<Matrix4x4>(matrices))),
        };
        foreach (var (what, call) in calls)
        {
            Throws<ArgumentException>(call, $"{stage}: an unregistered id with a {what}", "no shader property has the id");
            NothingIsStoredUnderTheUnregisteredId($"{stage}, after the {what}");
        }
    }

    private static void NothingIsStoredUnderTheUnregisteredId(string stage)
    {
        Ensure(Shader.GetGlobalVectorArray(UnregisteredId) == null && Shader.GetGlobalMatrixArray(UnregisteredId) == null, $"{stage}: a refused id stores nothing");
        var (vectorList, matrixList) = (new List<Vector4> { Vector4.one }, new List<Matrix4x4> { Matrix4x4.identity });
        Shader.GetGlobalVectorArray(UnregisteredId, vectorList);
        Shader.GetGlobalMatrixArray(UnregisteredId, matrixList);
        Ensure(vectorList.Count == 0 && matrixList.Count == 0, $"{stage}: the list getters find no array under a refused id");
        Ensure(!Shader.Globals.VectorArrays.ContainsKey(UnregisteredId) && !Shader.Globals.MatrixArrays.ContainsKey(UnregisteredId), $"{stage}: the global store holds no entry under a refused id");
    }

    private static void CaptureAndCheck(string checkpoint)
    {
        GraphicsSnapshotFixture.Capture();
        GraphicsSnapshotFixture.Check(checkpoint);
    }

    private static void CaptureState(string checkpoint)
    {
        Settle();
        Trigger();
        CaptureAndCheck(checkpoint);
    }

    private static void SentinelsAreStored(Sentinels held, string when)
    {
        Ensure(Shader.GetGlobalVectorArray(held.VectorName) is { } vectors && vectors.SequenceEqual(held.VectorValues), $"{when}: the stored vector sentinel changed");
        Ensure(Shader.GetGlobalMatrixArray(held.MatrixName) is { } matrices && matrices.SequenceEqual(held.MatrixValues), $"{when}: the stored matrix sentinel changed");
    }

    /// <summary>The stored sentinels and the world's global arrays, names and values of both kinds, are what they were.</summary>
    private static void SentinelsAreUnchanged(Sentinels held, string when)
    {
        SentinelsAreStored(held, when);
        CaptureState("same-arrays");
    }

    private static string FillerName(bool matrices, int index) => $"_GaFill{(matrices ? 'M' : 'V')}{index:D4}";

    /// <summary>Writes one new name of finite floats (four for a vector, sixteen for a matrix) to the world's own list of
    /// global arrays of one kind with the native binding, which leaves the managed store alone. A refusal throws.</summary>
    private static void WriteFiller(bool matrices, int index)
    {
        var bytes = Encoding.UTF8.GetBytes(FillerName(matrices, index));
        var floats = Enumerable.Range(0, matrices ? 16 : 4).Select(i => (float)(index + i)).ToArray();
        fixed (byte* name = bytes)
        fixed (float* data = floats)
            DisunityHost.ThrowIfError(matrices
                ? NativeBindings.disunity_shader_global_matrix_array_write(DisunityHost.WorldHandle, name, (uint)bytes.Length, data, 1)
                : NativeBindings.disunity_shader_global_vector_array_write(DisunityHost.WorldHandle, name, (uint)bytes.Length, data, 1));
    }

    private static bool IsCapacityRefusal(DisunityException error) =>
        error.Reason == DisunityErrorReason.InvalidArgument && error.Message.Contains(CapacityRefusal);

    /// <summary>Fills the world's own list of global arrays of one kind with new names until the world refuses one as a full
    /// list, and returns how many names it took. The world reports a full list as an invalid argument whose text names the
    /// limit, so any other error, which a loader fault or a bad name would be, is not caught.</summary>
    private static int FillNativeArrays(bool matrices)
    {
        for (var index = 0; index <= MaxNativeNames; index++)
        {
            try { WriteFiller(matrices, index); }
            catch (DisunityException error) when (IsCapacityRefusal(error)) { return index; }
        }
        throw new InvalidOperationException($"the world's list took more than {MaxNativeNames} names, so it has no limit to reach");
    }

    private static void NativeRefusalLeavesNoManagedCopy()
    {
        GraphicsSnapshotFixture.LoadWorld();
        try
        {
            var (kept, keptMatrices) = (Vectors(2, 21f), Matrices(2, 21f));
            Shader.SetGlobalVectorArray("_GaKeptVec", kept);
            Shader.SetGlobalMatrixArray("_GaKeptMat", keptMatrices);
            var held = new Sentinels("_GaKeptVec", kept, "_GaKeptMat", keptMatrices);
            CaptureState("capacity-sentinels");
            GraphicsSnapshotFixture.Check("remember");
            var (filledVectors, filledMatrices) = (FillNativeArrays(matrices: false), FillNativeArrays(matrices: true));
            GraphicsSnapshotFixture.Check("array-counts", (ulong)filledVectors, (ulong)filledMatrices);
            Settle();
            Trigger();
            GraphicsSnapshotFixture.Capture();
            GraphicsSnapshotFixture.Check("full-arrays", (ulong)filledVectors, (ulong)filledMatrices);
            GraphicsSnapshotFixture.Check("remember");
            RefusedArraysPastTheLimitLeaveTheSentinels(held);
            Ensure(Shader.GetGlobalVectorArray("_GaOverVec") == null && Shader.GetGlobalMatrixArray("_GaOverMat") == null, "a refused array is not stored");
            Ensure(Shader.GetGlobalVectorArray("_GaKeptVec")!.SequenceEqual(kept) && Shader.GetGlobalMatrixArray("_GaKeptMat")!.SequenceEqual(keptMatrices), "an earlier vector and matrix array are as they were");

            CaptureState("same-arrays");
            GraphicsSnapshotFixture.Check("full-arrays", (ulong)filledVectors, (ulong)filledMatrices);
        }
        finally
        {
            GraphicsSnapshotFixture.UnloadWorld();
        }
    }

    /// <summary>Calls every static array setter with valid values under a new name or id while the world's list of that kind is
    /// full. Each must throw the capacity error, and after each the stored sentinels and the world's global arrays, matrices
    /// included, are what they were.</summary>
    private static void RefusedArraysPastTheLimitLeaveTheSentinels(Sentinels held)
    {
        var (vectors, matrices) = (Vectors(3, 31f), Matrices(3, 31f));
        var refused = new (string What, Action Call)[]
        {
            ("vector array", () => Shader.SetGlobalVectorArray("_GaOverVec", vectors)),
            ("vector list by id", () => Shader.SetGlobalVectorArray(Shader.PropertyToID("_GaOverVec"), new List<Vector4>(vectors))),
            ("matrix array", () => Shader.SetGlobalMatrixArray("_GaOverMat", matrices)),
            ("matrix list by id", () => Shader.SetGlobalMatrixArray(Shader.PropertyToID("_GaOverMat"), new List<Matrix4x4>(matrices))),
        };
        foreach (var (what, call) in refused)
        {
            Throws<DisunityException>(call, $"a {what} past the world's limit", "InvalidArgument", CapacityRefusal);
            Ensure(Shader.GetGlobalVectorArray("_GaOverVec") == null && Shader.GetGlobalMatrixArray("_GaOverMat") == null, $"a refused {what} is not stored");
            SentinelsAreUnchanged(held, $"after a refused {what}");
        }
    }

    private static void ArraysSetBeforeLoadAreSentWhenTheWorldLoads()
    {
        var (vectors, matrices) = (Vectors(2, 8f), Matrices(2, 8f));
        Shader.SetGlobalVectorArray("_GaPreVec", vectors);
        Shader.SetGlobalMatrixArray("_GaPreMat", new List<Matrix4x4>(matrices));
        var held = new Sentinels("_GaPreVec", vectors, "_GaPreMat", matrices);
        var material = new Material(Material.SpriteLit);
        material.SetVectorArray("_GaMaterialVec", Vectors(1, 1f));
        for (var load = 0; load < 3; load++)
        {
            if (load > 0)
            {
                RefuseUnregisteredId($"before load {load}, with no world loaded");
                SentinelsAreStored(held, $"before load {load}, after the refusals with no world loaded");
            }
            GraphicsSnapshotFixture.LoadWorld();
            try
            {
                CaptureState("reloaded-arrays");
                GraphicsSnapshotFixture.Check(load == 0 ? "remember" : "same-arrays");
                NothingIsStoredUnderTheUnregisteredId($"load {load}");
                RefuseUnregisteredId($"load {load}, with a world loaded");
                SentinelsAreUnchanged(held, $"load {load}, after the refusals with a world loaded");
            }
            finally
            {
                GraphicsSnapshotFixture.UnloadWorld();
            }
        }
    }
}
