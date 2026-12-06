using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;
using EngineObject = UnityEngine.Object;

/// <summary>
/// The pipeline asks the context whether any script wants OnRenderObject, and then invokes those scripts.
/// </summary>
internal static class RenderObjectCallbackTests
{
    private sealed class Drawn : MonoBehaviour
    {
        public int calls;
        internal Action? AfterDraw;
        private void OnRenderObject()
        {
            calls++;
            AfterDraw?.Invoke();
        }
    }

    private sealed class Plain : MonoBehaviour
    {
        public int updates;
        private void Update() => updates++;
    }

    private class DrawnBase : MonoBehaviour
    {
        public int calls;
        protected void OnRenderObject() => calls++;
    }

    private sealed class DrawnDerived : DrawnBase { }

    [ManagedTest("RenderObjectCallbackTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 242)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            InvokesOnlyEligibleScripts();
            HotQueryDoesNotAllocate();
            RosterChangesDuringInvocation();
        }
        finally { DisunityHost.UnloadWorld(); }
        Console.WriteLine("PASS: the context tracks active OnRenderObject receivers in creation order with an allocation-free query");
    }

    private static void InvokesOnlyEligibleScripts()
    {
        var context = new ScriptableRenderContext();
        DisunityHost.CreateGameObject().AddComponent<Plain>();
        Expect.That(!context.HasInvokeOnRenderObjectCallbacks(), "a script without OnRenderObject asks for no callback");
        var drawn = DisunityHost.CreateGameObject().AddComponent<Drawn>();
        Expect.That(context.HasInvokeOnRenderObjectCallbacks(), "an enabled script with OnRenderObject asks for the callback");
        context.InvokeOnRenderObjectCallback();
        Expect.That(drawn.calls == 1, $"the callback runs the script's OnRenderObject once: {drawn.calls}");
        drawn.enabled = false;
        Expect.That(!context.HasInvokeOnRenderObjectCallbacks(), "a disabled script asks for no callback");
        context.InvokeOnRenderObjectCallback();
        Expect.That(drawn.calls == 1, "a disabled script is not called");
        drawn.enabled = true;
        drawn.gameObject.SetActive(false);
        Expect.That(!context.HasInvokeOnRenderObjectCallbacks(), "a script on an inactive object asks for no callback");
        drawn.gameObject.SetActive(true);
        var derived = DisunityHost.CreateGameObject().AddComponent<DrawnDerived>();
        context.InvokeOnRenderObjectCallback();
        Expect.That(drawn.calls == 2 && derived.calls == 1, $"a base class's OnRenderObject counts: {drawn.calls} {derived.calls}");
        EngineObject.DestroyImmediate(derived);
        EngineObject.Destroy(drawn);
        DisunityHost.Step(0);
        Expect.That(!context.HasInvokeOnRenderObjectCallbacks(), "destroyed scripts no longer ask for callbacks");
        context.InvokeOnRenderObjectCallback();
        Expect.That(drawn.calls == 2 && derived.calls == 1, "destroyed scripts are not invoked");
    }

    private static void RosterChangesDuringInvocation()
    {
        var context = new ScriptableRenderContext();
        var calls = new List<int>();
        var first = new GameObject().AddComponent<Drawn>();
        var second = new GameObject().AddComponent<Drawn>();
        Drawn? added = null;
        first.AfterDraw = () =>
        {
            calls.Add(1);
            if (added is null)
            {
                added = new GameObject().AddComponent<Drawn>();
                added.AfterDraw = () => calls.Add(3);
            }
        };
        second.AfterDraw = () => calls.Add(2);
        context.InvokeOnRenderObjectCallback();
        Expect.Sequence([1, 2], calls, "a script added during the call waits for the next invocation");
        calls.Clear();
        context.InvokeOnRenderObjectCallback();
        Expect.Sequence([1, 2, 3], calls, "new scripts run at the end of the next invocation");
        EngineObject.DestroyImmediate(first.gameObject);
        EngineObject.DestroyImmediate(second.gameObject);
        EngineObject.DestroyImmediate(added!.gameObject);
    }

    private static void HotQueryDoesNotAllocate()
    {
        var context = new ScriptableRenderContext();
        var receiver = new GameObject().AddComponent<Drawn>();
        CheckQueryAllocation(context, expected: true);
        receiver.enabled = false;
        CheckQueryAllocation(context, expected: false);
    }

    private static void CheckQueryAllocation(ScriptableRenderContext context, bool expected)
    {
        for (var i = 0; i < 32; i++) context.HasInvokeOnRenderObjectCallbacks();
        var before = GC.GetAllocatedBytesForCurrentThread();
        var actual = context.HasInvokeOnRenderObjectCallbacks();
        var bytes = GC.GetAllocatedBytesForCurrentThread() - before;
        Expect.Equal(expected, actual, "hot callback eligibility");
        Expect.Equal(0L, bytes, $"hot callback query with eligibility {expected} must not allocate");
    }
}
