using System.Collections;
using Disunity.Hosting;
using UnityEngine;
using EngineObject = UnityEngine.Object;

internal static class UiTeardownRegistryTests
{
    private sealed class Tracked : MonoBehaviour
    {
        public static readonly List<Tracked> Registry = new();
        public static bool ReenterParentMessage;
        public int Enables;
        public int Disables;
        public bool DisableState;
        public bool StartDuringTeardown;

        private void OnEnable() { Enables++; Registry.Add(this); }
        private void OnDisable() { Disables++; DisableState = isActiveAndEnabled; Registry.Remove(this); }
        private void OnDestroy() { if (StartDuringTeardown) StartCoroutine(Empty()); }
        private void OnTransformParentChanged() { if (ReenterParentMessage && isActiveAndEnabled) Registry.Add(this); }
        private void OnCanvasHierarchyChanged() { if (ReenterParentMessage && isActiveAndEnabled) Registry.Add(this); }
        private void OnRectTransformDimensionsChange() { if (ReenterParentMessage && isActiveAndEnabled) Registry.Add(this); }
        private void OnCanvasGroupChanged() { if (ReenterParentMessage && isActiveAndEnabled) Registry.Add(this); }
        private static IEnumerator Empty() { yield return null; }
    }

    private sealed class DisableMutator : MonoBehaviour
    {
        public Tracked? Target;
        public bool Throw;
        private void OnDisable()
        {
            if (Throw) throw new InvalidOperationException("disable probe");
            if (Target is null) return;
            Target.enabled = !Target.enabled;
            Target.gameObject.SetActive(!Target.gameObject.activeSelf);
        }
    }

    private sealed class Walker
    {
        public int Reads;
        public int Failures;
        public void Run()
        {
            foreach (var entry in Tracked.Registry.ToArray())
            {
                try { _ = entry.GetComponent<CanvasRenderer>()!.GetColor(); Reads++; }
                catch (ObjectDisposedException) { Failures++; }
            }
        }
    }

    [ManagedTest("ui-teardown-registry", Library = LibraryUse.Before, InFullRun = true, Order = 274)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            Check("destroy then toggle object or parent", failures, ToggleBeforeCleanup);
            Check("destroy then reparent into and out of inactive parent", failures, ReparentBeforeCleanup);
            Check("instantiate then destroy in the same frame", failures, CloneBeforeCleanup);
            Check("lifecycle callbacks toggle enabled and active", failures, CallbackMutations);
            Check("teardown hierarchy callbacks and coroutine", failures, TeardownCallbacks);
            Check("throwing OnDisable does not strand siblings", failures, ThrowingDisable);
        }
        finally { Tracked.Registry.Clear(); DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: UI teardown leaves no destroyed registry entries");
    }

    private static void Check(string name, List<string> failures, Action scenario)
    {
        try { scenario(); Console.WriteLine($"CASE PASS: {name}"); }
        catch (Exception error) { failures.Add($"{name}: {error.Message}"); Console.WriteLine($"CASE FAIL: {name}: {error.Message}"); }
    }

    private static GameObject NewTracked(string name, Transform? parent = null, bool active = true)
    {
        var owner = new GameObject(name);
        if (parent is not null) owner.transform.SetParent(parent);
        owner.AddComponent<CanvasRenderer>();
        owner.AddComponent<Tracked>();
        owner.SetActive(active);
        return owner;
    }

    private static void Reset() { Tracked.Registry.Clear(); Tracked.ReenterParentMessage = false; }

    private static void Verify(GameObject owner, Tracked tracked, Walker walker, int minimumReads = 0)
    {
        DisunityHost.Step(0.01f);
        walker.Run();
        Expect.That(!Tracked.Registry.Any(item => !item), "registry contains a destroyed script after cleanup");
        Expect.That(walker.Failures == 0, $"canvas walker saw {walker.Failures} ObjectDisposedException(s)");
        Expect.That(walker.Reads >= minimumReads, "canvas walker did not read the live registry entry");
        Expect.That(tracked.Enables == tracked.Disables, $"enable/disable mismatch {tracked.Enables}/{tracked.Disables}");
        Expect.That(!tracked.DisableState, "isActiveAndEnabled was true after OnDisable began");
        Expect.That(!owner || Tracked.Registry.Contains(tracked), "a live enabled script disappeared from the registry");
    }

    private static void ToggleBeforeCleanup()
    {
        foreach (var targetParent in new[] { false, true })
        foreach (var toggleParent in new[] { false, true })
        foreach (var mode in new[] { 0, 1, 2 })
        {
            Reset();
            var parent = new GameObject("parent");
            var owner = targetParent ? new GameObject("child") : parent;
            if (targetParent) owner.transform.SetParent(parent.transform);
            var tracked = owner.AddComponent<Tracked>();
            owner.AddComponent<CanvasRenderer>();
            DisunityHost.Step(0.01f);
            EngineObject.Destroy(targetParent ? parent : owner);
            var toggleTarget = toggleParent ? parent : owner;
            if (mode == 0) toggleTarget.SetActive(false);
            else if (mode == 1) toggleTarget.SetActive(true);
            else { toggleTarget.SetActive(false); toggleTarget.SetActive(true); }
            var walker = new Walker();
            Canvas.WillRenderCanvases callback = walker.Run;
            Canvas.willRenderCanvases += callback;
            try { DisunityHost.Step(0.01f); }
            finally { Canvas.willRenderCanvases -= callback; }
            walker.Run();
            Expect.That(Tracked.Registry.All(item => item), $"destroyed registry entry after parent={targetParent}, mode={mode}");
            Expect.That(walker.Failures == 0, "walker failed after pending-destroy activation change");
            Expect.That(tracked.Enables == tracked.Disables && !tracked.DisableState, "lifecycle balance or OnDisable state");
        }
    }

    private static void ReparentBeforeCleanup()
    {
        Reset();
        var inactive = new GameObject("inactive");
        inactive.SetActive(false);
        var owner = NewTracked("moving");
        var tracked = owner.GetComponent<Tracked>()!;
        EngineObject.Destroy(owner);
        owner.transform.SetParent(inactive.transform);
        owner.transform.SetParent(null);
        var walker = new Walker();
        Verify(owner, tracked, walker);

        Reset();
        var child = NewTracked("clone", inactive.transform);
        child.SetActive(true);
        var clone = child.GetComponent<Tracked>()!;
        EngineObject.Destroy(child);
        inactive.SetActive(true);
        Verify(child, clone, new Walker());
    }

    private static void CloneBeforeCleanup()
    {
        foreach (var active in new[] { false, true })
        {
            Reset();
            var template = NewTracked("template", active: active);
            var clone = EngineObject.Instantiate(template);
            var tracked = clone.GetComponent<Tracked>()!;
            EngineObject.Destroy(clone);
            var walker = new Walker();
            Verify(clone, tracked, walker);
            EngineObject.Destroy(template);
            DisunityHost.Step(0.01f);
        }
        Reset();
        var inactive = new GameObject("inactive-parent");
        inactive.SetActive(false);
        var seed = NewTracked("seed", active: false);
        var cloneUnderInactive = EngineObject.Instantiate(seed, inactive.transform);
        var trackedClone = cloneUnderInactive.GetComponent<Tracked>()!;
        EngineObject.Destroy(cloneUnderInactive);
        inactive.SetActive(true);
        Verify(cloneUnderInactive, trackedClone, new Walker());
    }

    private static void CallbackMutations()
    {
        Reset();
        var owner = new GameObject("enable-mutator");
        var tracked = owner.AddComponent<EnableMutator>();
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(owner);
        DisunityHost.Step(0.01f);
        Expect.That(tracked.Enables == tracked.Disables, "OnEnable enabled/active toggles were not balanced after destroy");
        Expect.That(!tracked.DisableState, "OnDisable observed an active script");

        Reset();
        var parent = new GameObject("parent");
        var child = new GameObject("child");
        child.transform.SetParent(parent.transform);
        var toggler = child.AddComponent<DisableMutator>();
        var target = child.AddComponent<Tracked>();
        toggler.Target = target;
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(parent);
        DisunityHost.Step(0.01f);
        Expect.That(Tracked.Registry.Count == 0, "OnDisable mutations left a stale entry");
        Expect.That(target.Enables == target.Disables && !target.DisableState, "OnDisable mutation lifecycle contract");
    }

    private sealed class EnableMutator : MonoBehaviour
    {
        public int Enables;
        public int Disables;
        public bool DisableState;
        private bool _mutated;
        private void Awake()
        {
            gameObject.SetActive(false);
            gameObject.SetActive(true);
            enabled = false;
            enabled = true;
        }
        private void OnEnable()
        {
            Enables++;
            if (_mutated) return;
            _mutated = true;
            enabled = false;
            enabled = true;
            gameObject.SetActive(false);
            gameObject.SetActive(true);
        }
        private void OnDisable() { Disables++; DisableState = isActiveAndEnabled; }
    }

    private static void TeardownCallbacks()
    {
        Reset();
        Tracked.ReenterParentMessage = true;
        var parent = new GameObject("canvas-parent");
        parent.AddComponent<Canvas>();
        parent.AddComponent<CanvasGroup>();
        var owner = new GameObject("tearing");
        owner.transform.SetParent(parent.transform);
        var rect = owner.AddComponent<RectTransform>();
        owner.AddComponent<CanvasRenderer>();
        var tracked = owner.AddComponent<Tracked>();
        tracked.StartDuringTeardown = true;
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(owner);
        rect.sizeDelta = new Vector2(5, 5);
        parent.GetComponent<CanvasGroup>()!.alpha = 0.5f;
        parent.GetComponent<Canvas>()!.enabled = false;
        owner.transform.SetParent(null);
        DisunityHost.Step(0.01f);
        var laterStep = false;
        Canvas.WillRenderCanvases callback = () =>
        {
            foreach (var entry in Tracked.Registry)
                _ = entry.GetComponent<CanvasRenderer>()!.GetColor();
            laterStep = true;
        };
        Canvas.willRenderCanvases += callback;
        try { DisunityHost.Step(0.01f); }
        finally { Canvas.willRenderCanvases -= callback; }
        Expect.That(laterStep, "a stale registry entry skipped the later canvas subscriber step");
        Verify(owner, tracked, new Walker());
    }

    private static void ThrowingDisable()
    {
        Reset();
        var parent = new GameObject("parent");
        var first = new GameObject("throws");
        first.transform.SetParent(parent.transform);
        first.AddComponent<DisableMutator>().Throw = true;
        var second = NewTracked("sibling", parent.transform);
        var tracked = second.GetComponent<Tracked>()!;
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(parent);
        DisunityHost.Step(0.01f);
        var walker = new Walker();
        walker.Run();
        Expect.That(Tracked.Registry.Count == 0, "sibling remained registered after exception in another OnDisable");
        Expect.That(tracked.Enables == tracked.Disables && !tracked.DisableState, "sibling disable was skipped after exception");
        Expect.That(walker.Failures == 0, "canvas walker failed after throwing sibling disable");
    }
}
