using System.Collections;
using Disunity.Hosting;
using UnityEngine;
using EngineObject = UnityEngine.Object;

/// <summary>A UI object destroyed with deferred Destroy must stay readable through the frame's canvas update while
/// its OnDisable, which unregisters it from a mask's clip list, has not run yet. Each case destroys a registrar
/// (a script that joins a static list in OnEnable and leaves it in OnDisable) and a willRenderCanvases walker reads
/// every registered entry's CanvasRenderer, counting any ObjectDisposedException, exactly as a mask's clipping walk
/// would. The walker is registered first, so a destroy issued from another subscriber still leaves it holding a
/// stale entry.</summary>
internal static class ClipDestroyCanvasTests
{
    private sealed class Registrar : MonoBehaviour
    {
        public static readonly List<Registrar> Entries = new();
        private void OnEnable() => Entries.Add(this);
        private void OnDisable() => Entries.Remove(this);
    }

    private sealed class Driver : MonoBehaviour
    {
        public Action? InUpdate;
        public Action? InLateUpdate;
        private void Update() => InUpdate?.Invoke();
        private void LateUpdate() => InLateUpdate?.Invoke();
    }

    private sealed class Walker
    {
        public int Reads;
        public int Failures;
        public string? FirstFailure;

        public void Run()
        {
            foreach (var registrar in Registrar.Entries.ToArray())
            {
                var renderer = registrar.GetComponent<CanvasRenderer>()!;
                try
                {
                    _ = renderer.GetColor();
                    renderer.SetColor(Color.red);
                    Reads++;
                }
                catch (ObjectDisposedException failure)
                {
                    Failures++;
                    FirstFailure ??= failure.Message;
                }
            }
        }
    }

    [ManagedTest("clip-destroy-canvas", Library = LibraryUse.Before, InFullRun = true, Order = 268)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            Check("a: Destroy from Update", failures, DestroyFromUpdate);
            Check("b: Destroy from LateUpdate", failures, DestroyFromLateUpdate);
            Check("c: Destroy before the walker", failures, DestroyBeforeWalker);
            Check("c: Destroy after the walker", failures, DestroyAfterWalker);
            Check("d: parent from Update", failures, () => DestroyParentFromUpdate(false));
            Check("d: parent from LateUpdate", failures, () => DestroyParentFromUpdate(true));
            Check("e: Destroy from a coroutine", failures, DestroyFromCoroutine);
            Check("e: Destroy from a posted task", failures, DestroyFromPostedTask);
            Check("f: DestroyImmediate from Update", failures, DestroyImmediateFromUpdate);
            Check("g: retired access still throws", failures, RetiredAccessThrows);
        }
        finally { DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: deferred destruction stays readable through the frame's canvas update");
    }

    private static void Check(string name, List<string> failures, Action scenario)
    {
        try { scenario(); Console.WriteLine($"CASE PASS: {name}"); }
        catch (Exception error) { failures.Add($"{name}: {error.Message}"); Console.WriteLine($"CASE FAIL: {name}: {error.Message}"); }
    }

    private static (Registrar, CanvasRenderer) NewRegistrar()
    {
        Registrar.Entries.Clear();
        var owner = new GameObject("registrar");
        var script = owner.AddComponent<Registrar>();
        DisunityHost.Step(0.01f);
        Expect.That(Registrar.Entries.Count == 1 && EntriesHold(script), "the registrar joined the clip list");
        return (script, owner.AddComponent<CanvasRenderer>());
    }

    private static bool EntriesHold(Registrar registrar) => Registrar.Entries.Contains(registrar);

    private static void RunWalker(Walker walker)
    {
        Canvas.WillRenderCanvases handler = walker.Run;
        Canvas.willRenderCanvases += handler;
        try { DisunityHost.Step(0.01f); }
        finally { Canvas.willRenderCanvases -= handler; }
    }

    private static void ExpectClean(Walker walker, int reads)
    {
        Expect.That(walker.Failures == 0, $"canvas update threw ObjectDisposedException ({walker.FirstFailure}); read {walker.Reads} of {reads}+{walker.Failures}");
    }

    private static void DestroyFromUpdate()
    {
        var (registrar, renderer) = NewRegistrar();
        var walker = new Walker();
        var driver = new GameObject("driver").AddComponent<Driver>();
        driver.InUpdate = () => EngineObject.Destroy(registrar.gameObject);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 1);
        Expect.That(!registrar && !EntriesHold(registrar), "the object retired and left the clip list");
        Expect.Throws<ObjectDisposedException>(() => _ = renderer.GetColor(), "retired renderer direct access");
    }

    private static void DestroyFromLateUpdate()
    {
        var (registrar, renderer) = NewRegistrar();
        var walker = new Walker();
        var driver = new GameObject("driver").AddComponent<Driver>();
        driver.InLateUpdate = () => EngineObject.Destroy(registrar.gameObject);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 1);
        Expect.That(!registrar && !EntriesHold(registrar), "the object retired and left the clip list");
        Expect.Throws<ObjectDisposedException>(() => _ = renderer.GetColor(), "retired renderer direct access");
    }

    private static void DestroyBeforeWalker()
    {
        var (registrar, _) = NewRegistrar();
        var walker = new Walker();
        Canvas.WillRenderCanvases destroy = () => EngineObject.Destroy(registrar.gameObject);
        Canvas.willRenderCanvases += destroy;
        RunWalker(walker);
        Canvas.willRenderCanvases -= destroy;
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 0);
    }

    private static void DestroyAfterWalker()
    {
        var (registrar, _) = NewRegistrar();
        var walker = new Walker();
        Canvas.WillRenderCanvases destroy = () => EngineObject.Destroy(registrar.gameObject);
        Canvas.willRenderCanvases += walker.Run;
        Canvas.willRenderCanvases += destroy;
        try { DisunityHost.Step(0.01f); }
        finally
        {
            Canvas.willRenderCanvases -= destroy;
            Canvas.willRenderCanvases -= walker.Run;
        }
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 0);
        Expect.That(!registrar, "the object retired after the frame the destroy came from");
    }

    private static void DestroyParentFromUpdate(bool late)
    {
        var parent = new GameObject("parent");
        var child = new GameObject("child");
        child.transform.SetParent(parent.transform);
        var script = child.AddComponent<Registrar>();
        var renderer = child.AddComponent<CanvasRenderer>();
        DisunityHost.Step(0.01f);
        Expect.That(Registrar.Entries.Count == 1, "the child registrar joined the clip list");
        var walker = new Walker();
        var driver = new GameObject("driver").AddComponent<Driver>();
        if (late) driver.InLateUpdate = () => EngineObject.Destroy(parent);
        else driver.InUpdate = () => EngineObject.Destroy(parent);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 0);
        Expect.That(!script && !EntriesHold(script), "the child retired with its parent");
        Expect.Throws<ObjectDisposedException>(() => _ = renderer.GetColor(), "the child's retired renderer direct access");
    }

    private sealed class CoroutineRunner : MonoBehaviour
    {
        public GameObject? Target;
        private void Start() => StartCoroutine(Destroy());
        private IEnumerator Destroy()
        {
            yield return null;
            EngineObject.Destroy(Target);
        }
    }

    private static void DestroyFromCoroutine()
    {
        var (registrar, _) = NewRegistrar();
        var walker = new Walker();
        new GameObject("runner").AddComponent<CoroutineRunner>().Target = registrar.gameObject;
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 0);
    }

    private static void DestroyFromPostedTask()
    {
        var (registrar, _) = NewRegistrar();
        var walker = new Walker();
        var context = SynchronizationContext.Current ?? throw new InvalidOperationException("the world installed no synchronization context");
        context.Post(_ => EngineObject.Destroy(registrar.gameObject), null);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 1);
        DisunityHost.Step(0.01f);
        RunWalker(walker);
        ExpectClean(walker, 0);
    }

    private static void DestroyImmediateFromUpdate()
    {
        var (registrar, renderer) = NewRegistrar();
        var walker = new Walker();
        var driver = new GameObject("driver").AddComponent<Driver>();
        driver.InUpdate = () => EngineObject.DestroyImmediate(registrar.gameObject);
        RunWalker(walker);
        ExpectClean(walker, 0);
        Expect.That(!registrar && !EntriesHold(registrar), "DestroyImmediate retired the object at once");
        Expect.Throws<ObjectDisposedException>(() => _ = renderer.GetColor(), "immediately destroyed renderer direct access");
    }

    private static void RetiredAccessThrows()
    {
        var (registrar, renderer) = NewRegistrar();
        var owner = registrar.gameObject;
        EngineObject.Destroy(owner);
        Expect.That(registrar && registrar.gameObject && registrar.GetComponent<CanvasRenderer>() == renderer,
            "a pending object stays readable until the frame ends");
        DisunityHost.Step(0.01f);
        Expect.Throws<ObjectDisposedException>(() => _ = renderer.GetColor(), "retired renderer read");
        Expect.Throws<ObjectDisposedException>(() => renderer.SetColor(Color.white), "retired renderer write");
        Expect.Throws<ObjectDisposedException>(() => _ = owner.name, "retired owner read");
        Expect.Throws<ObjectDisposedException>(() => _ = registrar.name, "retired script read");
    }
}