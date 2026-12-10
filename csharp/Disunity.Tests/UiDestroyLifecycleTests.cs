using Disunity.Hosting;
using UnityEngine;
using EngineObject = UnityEngine.Object;

internal static class UiDestroyLifecycleTests
{
    private abstract class Registrar : MonoBehaviour
    {
        public static readonly List<Registrar> Entries = new();
        public bool ReadableDuringCallback;
        public int DisableCalls;
        public int DestroyCalls;

        protected void Register() => Entries.Add(this);
        protected void Unregister() => Entries.Remove(this);
        protected bool CanReadSelf()
        {
            try { return this && gameObject && transform != null; }
            catch (ObjectDisposedException) { return false; }
        }
    }

    private sealed class RemoveOnDisable : Registrar
    {
        private void OnEnable() => Register();
        private void OnDisable() { DisableCalls++; ReadableDuringCallback = CanReadSelf(); Unregister(); }
        private void OnDestroy() => DestroyCalls++;
    }

    private sealed class RemoveOnDestroy : Registrar
    {
        private void OnEnable() => Register();
        private void OnDisable() { DisableCalls++; ReadableDuringCallback = CanReadSelf(); }
        private void OnDestroy() { DestroyCalls++; ReadableDuringCallback = CanReadSelf(); Unregister(); }
    }

    [ManagedTest("ui-destroy-lifecycle", Library = LibraryUse.Before, InFullRun = true, Order = 267)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            Check("a: deferred GameObject", failures, DeferredObject);
            Check("b: immediate GameObject", failures, ImmediateObject);
            Check("c: parent and descendants", failures, ParentDescendants);
            Check("d: inactive child", failures, InactiveChild);
            Check("e: component only", failures, ComponentOnly);
            Check("f: callbacks can read themselves", failures, CallbackReads);
            Check("g: same subscriber after stale target", failures, SameSubscriber);
            Check("h: destruction from LateUpdate and canvas", failures, DestructionDuringFrameCallbacks);
        }
        finally { DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: UI registration lifecycle cases a-h");
    }

    private static void Check(string name, List<string> failures, Action scenario)
    {
        try { scenario(); Console.WriteLine($"CASE PASS: {name}"); }
        catch (Exception error) { failures.Add($"{name}: {error.Message}"); Console.WriteLine($"CASE FAIL: {name}: {error.Message}"); }
    }

    private static void Reset() => Registrar.Entries.Clear();

    private static GameObject NewObject(Transform? parent = null)
    {
        var owner = new GameObject("registrar");
        if (parent is not null) owner.transform.SetParent(parent);
        return owner;
    }

    private static void CheckRemoved(Registrar registrar, string message) =>
        Expect.That(!Registrar.Entries.Contains(registrar), message);

    private static void DeferredObject()
    {
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
        {
            Reset();
            var owner = NewObject();
            var registrar = (Registrar)owner.AddComponent(type);
            DisunityHost.Step(0.01f);
            EngineObject.Destroy(owner);
            DisunityHost.Step(0.01f);
            CheckRemoved(registrar, $"{type.Name} remained registered after Destroy");
            Expect.That(registrar.DestroyCalls == 1, $"{type.Name} OnDestroy count");
        }
    }

    private static void ImmediateObject()
    {
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
        {
            Reset();
            var owner = NewObject();
            var registrar = (Registrar)owner.AddComponent(type);
            DisunityHost.Step(0.01f);
            EngineObject.DestroyImmediate(owner);
            CheckRemoved(registrar, $"{type.Name} remained registered after DestroyImmediate");
            Expect.That(registrar.DestroyCalls == 1, $"{type.Name} OnDestroy count");
            Expect.Throws<ObjectDisposedException>(() => _ = owner.name, "destroyed owner direct access");
        }
    }

    private static void ParentDescendants()
    {
        foreach (var immediate in new[] { false, true })
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
        {
            Reset();
            var parent = NewObject();
            var child = NewObject(parent.transform);
            var grandchild = NewObject(child.transform);
            var registrars = new[] { child.AddComponent(type), grandchild.AddComponent(type) }.Cast<Registrar>().ToArray();
            DisunityHost.Step(0.01f);
            if (immediate) EngineObject.DestroyImmediate(parent); else EngineObject.Destroy(parent);
            if (!immediate) DisunityHost.Step(0.01f);
            foreach (var registrar in registrars) CheckRemoved(registrar, $"{type.Name} descendant remained registered");
            Expect.That(registrars.All(item => item.DestroyCalls == 1), $"{type.Name} descendant OnDestroy once");
        }
    }

    private static void InactiveChild()
    {
        Reset();
        var parent = NewObject();
        var child = NewObject(parent.transform);
        var registrar = child.AddComponent<RemoveOnDestroy>();
        DisunityHost.Step(0.01f);
        child.SetActive(false);
        Expect.That(registrar.DisableCalls == 1 && registrar.DestroyCalls == 0, "deactivation lifecycle before parent destroy");
        EngineObject.Destroy(parent);
        DisunityHost.Step(0.01f);
        CheckRemoved(registrar, "inactive child remained registered after parent destruction");
        Expect.That(registrar.DestroyCalls == 1, "awake then inactive child still receives OnDestroy");
    }

    private static void ComponentOnly()
    {
        foreach (var immediate in new[] { false, true })
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
        {
            Reset();
            var owner = NewObject();
            var registrar = (Registrar)owner.AddComponent(type);
            DisunityHost.Step(0.01f);
            if (immediate) EngineObject.DestroyImmediate(registrar); else EngineObject.Destroy(registrar);
            if (!immediate) DisunityHost.Step(0.01f);
            CheckRemoved(registrar, $"{type.Name} remained registered after component destruction");
            Expect.That(owner && registrar == null, "component destruction preserves owner and retires component");
        }
    }

    private static void CallbackReads()
    {
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
        {
            Reset();
            var owner = NewObject();
            var registrar = (Registrar)owner.AddComponent(type);
            DisunityHost.Step(0.01f);
            EngineObject.DestroyImmediate(owner);
            Expect.That(registrar.ReadableDuringCallback, $"{type.Name} could not read itself during unregister callback");
        }
    }

    private static void SameSubscriber()
    {
        Reset();
        var staleOwner = NewObject();
        var stale = staleOwner.AddComponent<CanvasRenderer>();
        var live = NewObject().AddComponent<CanvasRenderer>();
        EngineObject.DestroyImmediate(staleOwner);
        var liveReached = false;
        Canvas.WillRenderCanvases update = () => { _ = stale.GetColor(); _ = live.GetColor(); liveReached = true; };
        var before = DisunityHost.ScriptExceptionCount;
        Canvas.willRenderCanvases += update;
        try { DisunityHost.Step(0.01f); }
        finally { Canvas.willRenderCanvases -= update; }
        Expect.That(!liveReached, "the live target should not be reached after a throwing stale read in one subscriber");
        Expect.That(DisunityHost.ScriptExceptionCount == before + 1, "the one subscriber failure is reported once");
        Expect.Throws<ObjectDisposedException>(() => _ = stale.GetColor(), "destroyed renderer direct access");
        _ = live.GetColor();
    }

    private sealed class DestroyDriver : MonoBehaviour
    {
        public Action? Action;
        private void LateUpdate() => Action?.Invoke();
    }

    private static void DestructionDuringFrameCallbacks()
    {
        foreach (var canvas in new[] { false, true })
        foreach (var immediate in new[] { false, true })
        foreach (var subtree in new[] { false, true })
        foreach (var type in new[] { typeof(RemoveOnDisable), typeof(RemoveOnDestroy) })
            DestroyDuringFrameCallback(canvas, immediate, subtree, type);
    }

    private static void DestroyDuringFrameCallback(bool canvas, bool immediate, bool subtree, Type type)
    {
        Reset();
        var parent = NewObject();
        var owners = DestroyTargets(parent, subtree);
        var registrars = owners.Select(owner => (Registrar)owner.AddComponent(type)).ToArray();
        DisunityHost.Step(0.01f);
        var issued = false;
        void DestroyTarget()
        {
            if (issued) return;
            issued = true;
            if (immediate) EngineObject.DestroyImmediate(parent); else EngineObject.Destroy(parent);
        }
        if (canvas) RunCanvasCallback(DestroyTarget);
        else RunLateUpdateCallback(DestroyTarget);
        if (!immediate) DisunityHost.Step(0.01f);
        foreach (var registrar in registrars)
            CheckRemoved(registrar, $"canvas={canvas} immediate={immediate} subtree={subtree} {type.Name} stayed registered");
    }

    private static GameObject[] DestroyTargets(GameObject parent, bool subtree)
    {
        if (!subtree) return [parent];
        var child = NewObject(parent.transform);
        var grandchild = NewObject(child.transform);
        return [child, grandchild];
    }

    private static void RunCanvasCallback(Action callback)
    {
        Canvas.WillRenderCanvases destroy = () => callback();
        Canvas.willRenderCanvases += destroy;
        try { DisunityHost.Step(0.01f); }
        finally { Canvas.willRenderCanvases -= destroy; }
    }

    private static void RunLateUpdateCallback(Action callback)
    {
        var driver = NewObject().AddComponent<DestroyDriver>();
        driver.Action = callback;
        DisunityHost.Step(0.01f);
    }
}
