using System.Runtime.InteropServices;
using UnityEngine;
using Disunity.Hosting;
using Disunity.Play;
using UnityEngine.Rendering;
using PortableFixture;

internal static class LifecycleTests
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Result
    {
        public int Code;
        public ulong Detail;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ObjectState
    {
        public ulong Object;
        public float X, Y, Z, Rotation;
        public uint Material;
    }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate Result Export(ulong world, nint states, uint capacity, out uint count);

    private sealed class ProbeBehaviour(List<string> calls) : MonoBehaviour
    {
        public Action? OnStart { get; init; }
        public Action? OnUpdate { get; init; }
        public Action? OnLateUpdate { get; init; }
        public Action? OnDestruction { get; init; }

        private void Awake() => calls.Add("Awake");

        private void Start()
        {
            calls.Add("Start");
            OnStart?.Invoke();
        }

        private void Update()
        {
            calls.Add("Update");
            OnUpdate?.Invoke();
        }

        private void LateUpdate()
        {
            calls.Add("LateUpdate");
            OnLateUpdate?.Invoke();
        }

        private void OnDestroy()
        {
            calls.Add("OnDestroy");
            OnDestruction?.Invoke();
        }
    }

    private static void RequireCalls(List<string> calls, params string[] expected)
    {
        if (!calls.SequenceEqual(expected))
        {
            throw new InvalidOperationException(
                $"expected lifecycle [{string.Join(", ", expected)}], got [{string.Join(", ", calls)}]");
        }
    }

    private static void ReloadWorld()
    {
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
    }

    private static void LateAttachment(Export export, nint buffer)
    {
        ReloadWorld();
        DisunityHost.Step(0.125f);
        var calls = new List<string>();
        ProbeBehaviour? behaviour = null;
        behaviour = DisunityHost.AddComponent(new ProbeBehaviour(calls)
        {
            OnStart = () => behaviour!.gameObject.Transform.position = new Vector3(4.0f, 1.25f, -6.0f),
            OnUpdate = () => behaviour!.gameObject.Transform.rotationY = 0.5f,
            OnLateUpdate = () => behaviour!.gameObject.Transform.materialSlot = 2,
        });
        RequireCalls(calls, "Awake");
        for (var tick = 0; tick < 2; tick++)
        {
            DisunityHost.Step(0.125f);
            var result = export(DisunityHost.WorldHandle, buffer, 1, out var count);
            var state = Marshal.PtrToStructure<ObjectState>(buffer);
            if (result.Code != 0 || count != 1 || state.X != 4.0f || state.Y != 1.25f
                || state.Z != -6.0f || state.Rotation != 0.5f || state.Material != 2)
            {
                throw new InvalidOperationException("late lifecycle commands must apply in the same step");
            }
            if (tick == 0)
            {
                RequireCalls(calls, "Awake", "Start", "Update", "LateUpdate");
            }
        }
        RequireCalls(calls, "Awake", "Start", "Update", "LateUpdate", "Update", "LateUpdate");
        Console.WriteLine("PASS: late attachment starts once before update phases and applies commands in the same step");
    }

    private static void CallbackAttachment()
    {
        foreach (var phase in new[] { "Start", "Update", "LateUpdate" })
        {
            ReloadWorld();
            var parentCalls = new List<string>();
            var childCalls = new List<string>();
            var added = false;
            void AddChild()
            {
                if (!added)
                {
                    added = true;
                    DisunityHost.AddComponent(new ProbeBehaviour(childCalls));
                }
            }
            DisunityHost.AddComponent(new ProbeBehaviour(parentCalls)
            {
                OnStart = phase == "Start" ? AddChild : null,
                OnUpdate = phase == "Update" ? AddChild : null,
                OnLateUpdate = phase == "LateUpdate" ? AddChild : null,
            });
            DisunityHost.Step(0.125f);
            RequireCalls(parentCalls, "Awake", "Start", "Update", "LateUpdate");
            var first = phase == "LateUpdate" ? new[] { "Awake" } : phase == "Update" ? new[] { "Awake", "Start", "LateUpdate" } : new[] { "Awake", "Start", "Update", "LateUpdate" };
            RequireCalls(childCalls, first);
            DisunityHost.Step(0.125f);
            var second = first.Concat(phase == "LateUpdate" ? new[] { "Start", "Update", "LateUpdate" } : new[] { "Update", "LateUpdate" }).ToArray();
            RequireCalls(childCalls, second);
            DisunityHost.Step(0.125f);
            RequireCalls(childCalls, second.Concat(new[] { "Update", "LateUpdate" }).ToArray());
        }
        Console.WriteLine("PASS: attachment follows native phase eligibility");
    }

    private static void RemovalBeforeStart()
    {
        ReloadWorld();
        var calls = new List<string>();
        var behaviour = DisunityHost.AddComponent(new ProbeBehaviour(calls));
        behaviour.gameObject.Destroy();
        DisunityHost.Step(0.125f);
        DisunityHost.Step(0.125f);
        DisunityHost.UnloadWorld();
        RequireCalls(calls, "Awake", "OnDestroy");

        DisunityHost.LoadWorld();
        var removedCalls = new List<string>();
        ProbeBehaviour? removed = null;
        DisunityHost.AddComponent(new ProbeBehaviour(new List<string>())
        {
            OnStart = () => removed!.gameObject.Destroy(),
        });
        removed = DisunityHost.AddComponent(new ProbeBehaviour(removedCalls));
        DisunityHost.Step(0.125f);
        DisunityHost.Step(0.125f);
        DisunityHost.UnloadWorld();
        RequireCalls(removedCalls, "Awake", "OnDestroy");

        DisunityHost.LoadWorld();
        var destroyCalls = new List<string>();
        ProbeBehaviour? selfDestroying = null;
        selfDestroying = DisunityHost.AddComponent(new ProbeBehaviour(destroyCalls)
        {
            OnDestruction = () => selfDestroying!.gameObject.Destroy(),
        });
        DisunityHost.UnloadWorld();
        RequireCalls(destroyCalls, "Awake", "OnDestroy");
        Console.WriteLine("PASS: removal before startup never runs tick callbacks; destruction notifications run once");
    }

    [ManagedTest("LifecycleTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 4)]

    public static void Run(string nativePath)
    {
        DisunityHost.ConfigureNativeLibrary(nativePath);
        var inProcess = nativePath == Environment.ProcessPath;
        var image = inProcess ? System.Runtime.InteropServices.NativeLibrary.GetMainProgramHandle()
            : System.Runtime.InteropServices.NativeLibrary.Load(nativePath);
        var buffer = Marshal.AllocHGlobal(32);
        try
        {
            var export = Marshal.GetDelegateForFunctionPointer<Export>(
                System.Runtime.InteropServices.NativeLibrary.GetExport(image, "disunity_world_export_objects"));
            DisunityHost.LoadWorld();
            var behaviour = DisunityHost.AddComponent(new TriangleBehaviour(2));
            if (behaviour.GetType().Assembly == typeof(MonoBehaviour).Assembly)
            {
                throw new InvalidOperationException("fixture must derive from a separate assembly");
            }
            for (var tick = 1; tick <= 2; tick++)
            {
                DisunityHost.Step(0.125f);
                var result = export(DisunityHost.WorldHandle, buffer, 1, out var count);
                var state = Marshal.PtrToStructure<ObjectState>(buffer);
                if (result.Code != 0 || count != 1 || state.X != 4.0f || state.Y != 1.25f
                    || state.Z != -6.0f || state.Rotation != 0.5f || state.Material != 2)
                {
                    throw new InvalidOperationException("all callback commands must reach native state in the same step");
                }
                if (behaviour.Starts != 1 || behaviour.Updates != tick || behaviour.LateUpdates != tick)
                {
                    throw new InvalidOperationException("Start must run once and update phases once per step");
                }
            }
            LateAttachment(export, buffer);
            CallbackAttachment();
            RemovalBeforeStart();
            LifecycleDestructionTests.Run(image);
            CommandDestructionTests.Run(image);
        }
        finally
        {
            DisunityHost.UnloadWorld();
            Marshal.FreeHGlobal(buffer);
            if (!inProcess) System.Runtime.InteropServices.NativeLibrary.Free(image);
        }
        Console.WriteLine("PASS: external behaviour commands apply in the same step; Start runs once");
        ShaderGlobalsBelongToTheBridgeSession(nativePath);
        Console.WriteLine("PASS: command globals survive a world reload and end with the bridge session");
    }

    private static unsafe void ShaderGlobalsBelongToTheBridgeSession(string nativePath)
    {
        const string tint = "_BridgeTint", keyword = "BRIDGE_SESSION";
        const uint global = 1, link = 1, hasVector = 4;
        var tintId = Shader.PropertyToID(tint);
        var blue = new Vector4(0, 0, 1, 1);
        delegate* unmanaged<nint, int> configure = &PlayBridge.ConfigureNativeLibrary;
        delegate* unmanaged<int> unload = &PlayBridge.Unload;
        var path = Marshal.StringToCoTaskMemUTF8(nativePath);
        try
        {
            for (var session = 1; session <= 2; session++)
            {
                Expect.Equal(0, configure(path), "configure the play bridge");
                DisunityHost.LoadWorld();
                try
                {
                    Expect.Equal(tintId, Shader.PropertyToID(tint), "property IDs outlive bridge sessions");
                    Expect.Equal(new Vector4(), Shader.GetGlobalVector(tintId), $"session {session} starts without the previous tint");
                    Expect.That(!Shader.IsKeywordEnabled(keyword), "new session starts without the previous keyword");
                    Expect.That((WorldGraphicsTests.Read(global, link, tint).present & hasVector) == 0, "no inherited world tint");
                    Expect.That(!WorldGraphicsTests.KeywordOn(global, link, keyword), "no inherited world keyword");
                    using (var commands = new CommandBuffer())
                    {
                        commands.SetGlobalVector(tintId, blue);
                        commands.EnableShaderKeyword(keyword);
                        Graphics.ExecuteCommandBuffer(commands);
                    }
                    DisunityHost.UnloadWorld();
                    DisunityHost.LoadWorld();
                    Expect.Equal(blue, Shader.GetGlobalVector(tint), "ordinary reload keeps the tint");
                    Expect.That(Shader.IsKeywordEnabled(keyword), "ordinary reload keeps the keyword");
                    Expect.Near(1f, WorldGraphicsTests.Read(global, link, tint).vector_z, "reloaded world holds blue");
                    Expect.That(WorldGraphicsTests.KeywordOn(global, link, keyword), "reloaded world holds the keyword");
                }
                finally { Expect.Equal(0, unload(), "unload the play bridge"); }
            }
        }
        finally { Marshal.FreeCoTaskMem(path); }
    }
}
