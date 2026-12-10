using Disunity.Hosting;
using Disunity.Play;
using UnityEngine;

internal static class ManagedLifecycleTraceTests
{
    private sealed class FailingErrorWriter : StringWriter
    {
        public override void WriteLine(string? value)
        {
            if (value?.StartsWith("[lifecycle]", StringComparison.Ordinal) == true) throw new IOException("sink failed");
            base.WriteLine(value);
        }
    }

    private sealed class Probe : MonoBehaviour
    {
        public static bool ThrowInAwake;
        public readonly List<string> Calls = new();
        private void Awake() { Calls.Add("Awake"); if (ThrowInAwake) throw new InvalidOperationException("game failure"); }
        private void OnEnable() => Calls.Add("OnEnable");
        private void Start() => Calls.Add("Start");
        private void Update() => Calls.Add("Update");
    }

    private sealed class NativeFault : MonoBehaviour
    {
        private void Update() => throw EngineFault.Make("native lifecycle fault");
    }

    private sealed class TeardownFault : MonoBehaviour
    {
        private void OnDestroy() => throw EngineFault.Make("native teardown fault");
    }

    private sealed class NoUpdate : MonoBehaviour { }

    private sealed class NestedProbe : MonoBehaviour
    {
        public static bool Nest;
        private void Awake()
        {
            if (!Nest) return;
            Nest = false;
            DisunityHost.CreateGameObject().AddComponent<NestedProbe>();
        }
    }

    private sealed class Logged : ILogHandler, IDisposable
    {
        private readonly ILogHandler _previous = Debug.unityLogger.logHandler;
        public readonly List<Exception> Exceptions = new();
        public Logged() => Debug.unityLogger.logHandler = this;
        public void LogFormat(LogType type, UnityEngine.Object? context, string format, params object?[] args) { }
        public void LogException(Exception exception, UnityEngine.Object? context) => Exceptions.Add(exception);
        public void Dispose() => Debug.unityLogger.logHandler = _previous;
    }

    [ManagedTest("managed-lifecycle-trace", Library = LibraryUse.Before, InFullRun = true, Order = 192)]
    public static void Run()
    {
        DefaultOffFilterAndUnresolvedCallbacks();
        NestedCallbacksReserveTheWholeBudget();
        LongObjectNamePreservesTheCallbackAndOutcome();
        AThrowingTraceSinkDoesNotChangeCallbackResults();
        GameExceptionsAreContainedAndTraced();
        NativeFaultsRemainPropagated();
        DuplicateLoadPreservesTheActiveTrace();
        FailedTeardownResetsTheTrace();
        FailedBridgeStartupResetsTheTrace();
        Console.WriteLine("PASS: managed lifecycle traces are filtered, bounded and preserve callback outcomes");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static string Capture(Action action)
    {
        using var output = new StringWriter();
        var previous = Console.Error;
        Console.SetError(output);
        try { action(); }
        finally { Console.SetError(previous); }
        return output.ToString();
    }

    private static void DefaultOffFilterAndUnresolvedCallbacks()
    {
        DisunityHost.LoadWorld();
        try
        {
            var output = Capture(() =>
            {
                DisunityHost.AddComponent(new Probe()).gameObject.name = "ignored";
                DisunityHost.Step(0.02f);
            });
            Require(!output.Contains("[lifecycle]"), "lifecycle tracing is off by default");

            output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+Probe", 32);
                var other = DisunityHost.CreateGameObject();
                other.name = "other";
                other.AddComponent<NoUpdate>();
                var chosen = DisunityHost.CreateGameObject();
                chosen.name = "chosen";
                chosen.AddComponent<Probe>();
                var second = DisunityHost.CreateGameObject();
                second.name = "same type";
                second.AddComponent<Probe>();
                DisunityHost.Step(0.02f);
            });
            Require(output.Contains("object=chosen") && output.Contains("message=Awake event=begin")
                && output.Contains("message=Awake event=return"), "the selected instance has begin and successful outcome rows");
            Require(output.IndexOf("message=Awake event=begin", StringComparison.Ordinal)
                < output.IndexOf("message=Awake event=return", StringComparison.Ordinal)
                && output.IndexOf("message=Awake event=return", StringComparison.Ordinal)
                < output.IndexOf("message=OnEnable event=begin", StringComparison.Ordinal),
                "sequence rows preserve callback begin, outcome and lifecycle order");
            Require(!output.Contains("object=other") && !output.Contains("NoUpdate"), "the exact type filter excludes other types");
            var rows = output.Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries)
                .Where(row => row.StartsWith("[lifecycle]", StringComparison.Ordinal)).ToArray();
            Require(rows.Length <= 32, "the trace respects its configured row bound");
            Require(rows.All(row => row.Length <= 512), "each trace record has a bounded line length");
            var identities = rows.Select(row => row.Split("component=", 2)[1].Split(' ')[0]).Distinct().ToArray();
            Require(identities.Length == 3 && identities.All(identity => identity != "0"), "same-type instances retain distinct native identities");

            output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+NoUpdate", 8);
                ScriptMessages.Invoke(new NoUpdate(), 4, 99);
            });
            Require(!output.Contains("[lifecycle]"), "an unresolved callback has no trace rows");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void NestedCallbacksReserveTheWholeBudget()
    {
        DisunityHost.LoadWorld();
        try
        {
            var output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+NestedProbe", 2);
                NestedProbe.Nest = true;
                DisunityHost.CreateGameObject().AddComponent<NestedProbe>();
            });
            var rows = output.Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries)
                .Where(row => row.StartsWith("[lifecycle]", StringComparison.Ordinal)).ToArray();
            Require(rows.Length == 2 && rows[0].Contains("event=begin") && rows[1].Contains("event=return"),
                "begin reserves the outcome row before nested callbacks run");
            Require(rows[0].Split("seq=", 2)[1].Split(' ')[0] != rows[1].Split("seq=", 2)[1].Split(' ')[0],
                "begin and outcome rows have distinct ordered sequence ids");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void LongObjectNamePreservesTheCallbackAndOutcome()
    {
        DisunityHost.LoadWorld();
        try
        {
            var output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace(typeof(Probe).FullName!, 2);
                var owner = DisunityHost.CreateGameObject();
                owner.name = "long\r\nname" + new string('x', 700);
                owner.AddComponent<Probe>();
            });
            var rows = output.Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries);
            Require(rows.Length == 2 && rows.All(row => row.Length <= 512
                && row.StartsWith("[lifecycle]", StringComparison.Ordinal)),
                "long metadata stays in two bounded records");
            Require(rows[0].Contains("message=Awake event=begin", StringComparison.Ordinal)
                && rows[1].Contains("message=Awake event=return", StringComparison.Ordinal),
                "bounding the row preserves the callback and outcome fields");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void AThrowingTraceSinkDoesNotChangeCallbackResults()
    {
        DisunityHost.LoadWorld();
        var previous = Console.Error;
        try
        {
            using var logged = new Logged();
            DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+Probe", 8);
            Console.SetError(new FailingErrorWriter());
            Probe.ThrowInAwake = true;
            var owner = DisunityHost.CreateGameObject();
            var component = owner.AddComponent<Probe>();
            Probe.ThrowInAwake = false;
            DisunityHost.Step(0.02f);
            Require(component.Calls.Contains("Update"), "trace sink errors leave callback execution intact");
            Require(logged.Exceptions.Count == 1, "trace sink errors leave game exception reporting intact");
        }
        finally
        {
            Probe.ThrowInAwake = false;
            Console.SetError(previous);
            DisunityHost.UnloadWorld();
        }
    }

    private static void DuplicateLoadPreservesTheActiveTrace()
    {
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+Probe", 8);
            Expect.Throws<InvalidOperationException>(DisunityHost.LoadWorld, "duplicate world load");
            var output = Capture(() =>
            {
                DisunityHost.AddComponent(new Probe());
                DisunityHost.Step(0.02f);
            });
            Require(output.Contains("[lifecycle]"), "duplicate load refusal preserves active trace configuration");
        }
        finally { DisunityHost.UnloadWorld(); }
        Require(!ScriptMessages.LifecycleTraceEnabled, "clean unload resets tracing before the next load");
    }

    private static void FailedTeardownResetsTheTrace()
    {
        DisunityHost.LoadWorld();
        DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+TeardownFault", 8);
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<TeardownFault>();
        Expect.Throws<DisunityException>(DisunityHost.UnloadWorld, "native fault during teardown");
        Require(!ScriptMessages.LifecycleTraceEnabled, "failed teardown resets tracing before the next load");
    }

    private static unsafe void FailedBridgeStartupResetsTheTrace()
    {
        DisunityHost.ConfigureLifecycleTrace(typeof(Probe).FullName!, 2);
        delegate* unmanaged<nint, int> run = &PlayBridge.Run;
        Require(run(0) == -3, "invalid bridge request retains the startup failure status");
        Require(!DisunityHost.IsLoaded && !ScriptMessages.LifecycleTraceEnabled,
            "failed bridge startup clears tracing even if there is no world to unload");
    }

    private static void GameExceptionsAreContainedAndTraced()
    {
        DisunityHost.LoadWorld();
        try
        {
            using var logged = new Logged();
            var output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+Probe", 16);
                Probe.ThrowInAwake = true;
                var owner = DisunityHost.CreateGameObject();
                owner.name = "throws";
                var failing = owner.AddComponent<Probe>();
                Probe.ThrowInAwake = false;
                DisunityHost.Step(0.02f);
                Require(failing.Calls.Contains("OnEnable") && failing.Calls.Contains("Start")
                    && failing.Calls.Contains("Update"), "later callbacks continue after the contained Awake exception");
            });
            Require(output.Contains("message=Awake event=game-exception"), "the wrapped game exception has a distinct outcome");
            Require(!output.Contains("game failure", StringComparison.Ordinal), "trace rows exclude exception text");
            Require(logged.Exceptions.Count == 1, "the game exception is still reported through the existing logger");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void NativeFaultsRemainPropagated()
    {
        DisunityHost.LoadWorld();
        try
        {
            var output = Capture(() =>
            {
                DisunityHost.ConfigureLifecycleTrace("ManagedLifecycleTraceTests+NativeFault", 8);
                var owner = DisunityHost.CreateGameObject();
                owner.name = "fault";
                owner.AddComponent<NativeFault>();
                Expect.Throws<DisunityException>(() => DisunityHost.Step(0.02f), "native fault from Update");
            });
            Require(output.Contains("message=Update event=native-fault"), "native fault is traced before propagation");
            Require(!output.Contains("native lifecycle fault", StringComparison.Ordinal), "native fault text is excluded from trace rows");
        }
        finally { DisunityHost.UnloadWorld(); }
        DisunityHost.LoadWorld();
        try
        {
            var output = Capture(() =>
            {
                DisunityHost.AddComponent(new Probe());
                DisunityHost.Step(0.02f);
            });
            Require(!output.Contains("[lifecycle]"), "the trace configuration resets after a faulted run");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
