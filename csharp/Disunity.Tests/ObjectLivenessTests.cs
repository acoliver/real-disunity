using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using Object = UnityEngine.Object;

internal static class ObjectLivenessTests
{
    [ManagedTest("ObjectLivenessTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 61)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        GameObject oldWorldObject;
        try
        {
            NativeAbortAndReuse();
            DeferredDestruction();
            ImmediateDestruction();
            ComponentRemoval();
            oldWorldObject = new GameObject(new GameObject("old world").RawHandle);
            Expect.That(oldWorldObject, "untracked wrapper is live in its world");
        }
        finally { DisunityHost.UnloadWorld(); }

        DisunityHost.LoadWorld();
        try
        {
            AssertDead(oldWorldObject, "an old wrapper stays dead in a new world");
            Expect.That(new GameObject("new world"), "the new world has independent live handles");
            Console.WriteLine("PASS: object and component liveness across retirement, reuse and world reload");
#if DEBUG
            RepeatedChecks();
            UnrelatedRetirement();
#endif
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static unsafe void NativeAbortAndReuse()
    {
        var world = DisunityHost.WorldHandle;
        ulong construction, handle;
        DisunityHost.ThrowIfError(NativeBindings.disunity_construction_begin(world, &construction));
        DisunityHost.ThrowIfError(NativeBindings.disunity_construction_object_create(world, construction, &handle));
        // Bypass managed invalidation and replace the native object before checking the old wrapper again.
        var old = new GameObject(handle);
        var transform = old.transform;
        Expect.That(old && transform, "unpublished objects and components are live by handle");
        DisunityHost.ThrowIfError(NativeBindings.disunity_construction_abort(world, construction));
        var replacement = new GameObject("replacement");
        Expect.That(replacement && replacement.RawHandle != handle, "the replacement has a new ABI identity");
        AssertDead(old, "native construction abort invalidates a cached live object within the same frame");
        AssertDead(transform, "native construction abort invalidates the object's component");
    }

    private static unsafe void DeferredDestruction()
    {
        var parent = new GameObject("parent");
        var child = new GameObject("child");
        child.transform.SetParent(parent.transform);
        var component = child.AddComponent<CanvasGroup>();
        Expect.That(parent && child && component, "the hierarchy starts alive");
        Object.Destroy(parent);
        Expect.That(parent && child && component, "Destroy stays visible until end of frame");
        // Retire storage directly so the managed host cannot mark wrappers dead first.
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_world_advance(DisunityHost.WorldHandle, 0, 1, &work));
        while (work.kind == 1)
        {
            Expect.That(work.message is 13 or 14 or 15, "only host frame callbacks are present");
            DisunityHost.ThrowIfError(NativeBindings.disunity_world_resume(DisunityHost.WorldHandle, work.ticket, 0, null, 0, &work));
        }
        Expect.Equal(0u, work.kind, "native frame completed");
        AssertDead(parent, "end of frame retires the parent");
        AssertDead(child, "native retirement cascades to the child");
        AssertDead(component, "native retirement cascades to the child's component");
    }

    private static void ImmediateDestruction()
    {
        var parent = new GameObject("immediate parent");
        var child = new GameObject("immediate child");
        child.transform.SetParent(parent.transform);
        var component = child.AddComponent<CanvasGroup>();
        Expect.That(parent && child && component, "prime the live hierarchy");
        Object.DestroyImmediate(parent);
        AssertDead(parent, "DestroyImmediate hides the parent before returning");
        AssertDead(child, "DestroyImmediate hides the child before returning");
        AssertDead(component, "DestroyImmediate hides the component before returning");
    }

    private static void ComponentRemoval()
    {
        var owner = new GameObject("component owner");
        var component = owner.AddComponent<CanvasGroup>();
        Expect.That(component && owner.GetComponent<CanvasGroup>() == component, "component starts live and discoverable");
        Object.Destroy(component);
        Expect.That(component && owner.GetComponent<CanvasGroup>() == component, "pending component stays visible");
        DisunityHost.Step(0);
        AssertDead(component, "retired component compares null");
        Expect.That(owner && owner.GetComponent<CanvasGroup>() is null, "owner survives and lookup excludes the removed component");
        var replacement = owner.AddComponent<CanvasGroup>();
        Expect.That(replacement && owner.GetComponent<CanvasGroup>() == replacement, "only the replacement is discoverable");
        AssertDead(component, "the replacement does not revive the retired component");
    }

    private static void AssertDead(Object target, string message) => Expect.That(target == null && !target, message);

#if DEBUG
    private sealed class UpdateProbe : MonoBehaviour
    {
        public Action? Check;
        private void Update() => Check?.Invoke();
    }

    private static void RepeatedChecks()
    {
        var driver = new GameObject("liveness probe").AddComponent<UpdateProbe>();
        var target = new GameObject("checked object");
        var component = target.AddComponent<CanvasGroup>();
        var calls = -1;
        driver.Check = () => calls = CountAliveQueries(target, component);
        DisunityHost.Step(0);
        Console.WriteLine($"Object liveness: {calls} native alive calls for 161 checks in one Update");
        Expect.That(calls is >= 0 and <= 1, $"repeated checks should use at most one native alive call, got {calls}");
    }

    private static void UnrelatedRetirement()
    {
        var survivors = Enumerable.Range(0, 32).Select(_ => new GameObject(new GameObject("survivor").RawHandle)).ToArray();
        var victim = new GameObject("unrelated");
        var untrackedVictim = new GameObject(victim.RawHandle);
        var driver = new GameObject("frame probe").AddComponent<UpdateProbe>();
        Expect.That(survivors.All(value => value) && untrackedVictim, "prime every wrapper before retirement");
        Object.Destroy(victim);
        DisunityHost.Step(0);
        var calls = 0;
        driver.Check = () =>
        {
            GameObject.OnNativeAliveQuery = () => calls++;
            try { Expect.That(survivors.All(value => value), "every unrelated wrapper remains live"); }
            finally { GameObject.OnNativeAliveQuery = null; }
        };
        DisunityHost.Step(0);
        AssertDead(untrackedVictim, "the retired wrapper must see native retirement");
        Console.WriteLine($"Object liveness: {calls} native alive calls for 32 survivors after one unrelated object retired");
        Expect.Equal(0, calls, "unrelated retirement must not revalidate the survivors");
    }

    private static int CountAliveQueries(GameObject target, CanvasGroup component)
    {
        var calls = 0;
        GameObject.OnNativeAliveQuery = () => calls++;
        try
        {
            Expect.That(target, "first liveness check");
            for (var i = 0; i < 32; i++)
            {
                Expect.That(target != null && target && component != null && component &&
                    target.GetComponent<CanvasGroup>() is { Destroyed: false }, "each check sees a live object");
            }
        }
        finally { GameObject.OnNativeAliveQuery = null; }
        return calls;
    }
#endif
}
