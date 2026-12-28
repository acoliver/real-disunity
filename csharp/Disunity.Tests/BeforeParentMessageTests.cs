using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static class BeforeParentMessageTests
{
    private sealed class Recorder : MonoBehaviour
    {
        public static readonly List<string> Events = new();
        public Transform? ExpectedParent;
        public bool CheckExpectedParent;
        public Transform? MoveAgain;
        public bool DestroyOnBefore;
        public bool ThrowOnBefore;
        private void OnBeforeTransformParentChanged()
        {
            Events.Add("before:" + name);
            if (CheckExpectedParent) Expect.That(transform.parent == ExpectedParent, "before handler sees the old parent");
            if (ThrowOnBefore) throw new InvalidOperationException("before probe");
            if (MoveAgain is not null) transform.SetParent(MoveAgain, false);
            if (DestroyOnBefore) UnityEngine.Object.DestroyImmediate(gameObject);
        }
        private void OnTransformParentChanged() => Events.Add("after:" + name);
    }

    private sealed class RegistryProbe : MonoBehaviour
    {
        public static readonly Dictionary<Transform, List<RegistryProbe>> Entries = new();
        private void OnEnable() => AddToCurrentCanvas();
        private void OnBeforeTransformParentChanged() => RemoveFromCurrentCanvas();
        private void OnTransformParentChanged() => AddToCurrentCanvas();
        private void OnDestroy() => RemoveFromCurrentCanvas();
        private void AddToCurrentCanvas()
        {
            var canvas = GetComponentInParent<Canvas>()?.transform;
            if (canvas is null) return;
            if (!Entries.TryGetValue(canvas, out var entries)) Entries.Add(canvas, entries = new());
            if (!entries.Contains(this)) entries.Add(this);
        }
        private void RemoveFromCurrentCanvas()
        {
            var canvas = GetComponentInParent<Canvas>()?.transform;
            if (canvas is not null && Entries.TryGetValue(canvas, out var entries)) entries.Remove(this);
        }
    }

    private sealed class MoveOnBefore : MonoBehaviour
    {
        public Transform? Destination;
        public bool DestroyDestination;
        private void OnBeforeTransformParentChanged()
        {
            if (DestroyDestination) UnityEngine.Object.DestroyImmediate(Destination!.gameObject);
            else transform.SetParent(Destination, false);
        }
    }

    private sealed class MoveParentUnderSelf : MonoBehaviour
    {
        public Transform? ParentToMove;
        private void OnBeforeTransformParentChanged() => ParentToMove!.SetParent(transform, false);
    }

    [ManagedTest("before-parent-message", Library = LibraryUse.Before, InFullRun = true, Order = 24)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            RunCase(nameof(BasicOrderAndEligibility), BasicOrderAndEligibility, failures);
            RunCase(nameof(SameParent), SameParent, failures);
            RunCase(nameof(AlreadyDestroyedObject), AlreadyDestroyedObject, failures);
            RunCase(nameof(HandlerMutations), HandlerMutations, failures);
            RunCase(nameof(DestroyedRequestedParent), DestroyedRequestedParent, failures);
            RunCase(nameof(NestedReparentKeepsRegistryAccurate), NestedReparentKeepsRegistryAccurate, failures);
            RunCase(nameof(HandlerMovesToRequestedCanvas), HandlerMovesToRequestedCanvas, failures);
            RunCase(nameof(ReparentingHandlersAreBounded), ReparentingHandlersAreBounded, failures);
            RunCase(nameof(DestroyedParentRestoresCanvasRegistry), DestroyedParentRestoresCanvasRegistry, failures);
            RunCase(nameof(CyclicParentRestoresCanvasRegistry), CyclicParentRestoresCanvasRegistry, failures);
            RunCase(nameof(SkewedMoveRestoresCanvasRegistry), SkewedMoveRestoresCanvasRegistry, failures);
            RunCase(nameof(RefusedAndSingularMoves), RefusedAndSingularMoves, failures);
            RunCase(nameof(CanvasRegistry), CanvasRegistry, failures);
        }
        finally { RegistryProbe.Entries.Clear(); DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: OnBeforeTransformParentChanged precedes successful parent moves");
    }

    private static void RunCase(string name, Action scenario, List<string> failures)
    {
        try { scenario(); Console.WriteLine($"CASE PASS: {name}"); }
        catch (Exception error) { failures.Add($"{name}: {error.Message}"); Console.WriteLine($"CASE FAIL: {name}: {error}"); }
    }

    private static void BasicOrderAndEligibility()
    {
        Recorder.Events.Clear();
        var oldParent = new GameObject("old");
        var newParent = new GameObject("new");
        var moved = new GameObject("moved");
        moved.transform.SetParent(oldParent.transform, false);
        var child = new GameObject("child");
        child.transform.SetParent(moved.transform, false);
        var top = moved.AddComponent<Recorder>();
        var below = child.AddComponent<Recorder>();
        top.ExpectedParent = oldParent.transform;
        top.CheckExpectedParent = true;
        below.ExpectedParent = moved.transform;
        below.CheckExpectedParent = true;
        moved.transform.SetParent(newParent.transform, false);
        Expect.Sequence(new[] { "before:moved", "before:child", "after:moved", "after:child" }, Recorder.Events,
            "subtree receives before then after in hierarchy order");

        Recorder.Events.Clear();
        moved.transform.SetParent(newParent.transform, false);
        moved.transform.SetSiblingIndex(0);
        Expect.Equal(0, Recorder.Events.Count, "same parent and sibling changes send no parent messages");

        var otherSibling = new GameObject("other sibling");
        otherSibling.transform.SetParent(newParent.transform, false);
        moved.transform.SetParent(newParent.transform, false);
        Expect.That(moved.transform.hasChanged, "same-parent SetParent marks changed");
        Expect.That(ReferenceEquals(newParent.transform.GetChild(0).gameObject, moved), "same-parent SetParent keeps sibling order");

        var disabled = new GameObject("disabled").AddComponent<Recorder>();
        disabled.enabled = false;
        var inactiveOwner = new GameObject("inactive");
        inactiveOwner.SetActive(false);
        var inactive = inactiveOwner.AddComponent<Recorder>();
        Recorder.Events.Clear();
        disabled.transform.SetParent(newParent.transform, false);
        inactive.transform.SetParent(newParent.transform, false);
        Expect.That(!Recorder.Events.Any(value => value.Contains("disabled", StringComparison.Ordinal)),
            "disabled scripts receive no before or after message");
        Expect.Sequence(new[] { "before:inactive", "after:inactive" }, Recorder.Events,
            "inactive objects match OnTransformParentChanged eligibility");
    }

    private static void SameParent()
    {
        var parent = new GameObject("already-parent");
        var owner = new GameObject("same-parent");
        owner.transform.SetParent(parent.transform, false);
        owner.transform.hasChanged = false;
        var watcher = owner.AddComponent<Recorder>();
        watcher.ExpectedParent = parent.transform;
        Recorder.Events.Clear();
        owner.transform.SetParent(parent.transform, false);
        Expect.That(owner.transform.hasChanged, "same-parent SetParent marks changed");
        Expect.Equal(0, Recorder.Events.Count, "same-parent SetParent sends no callbacks");
        var sibling = new GameObject("existing-sibling");
        sibling.transform.SetParent(parent.transform, false);
        owner.transform.SetParent(parent.transform, false);
        Expect.That(ReferenceEquals(parent.transform.GetChild(0).gameObject, owner), "same-parent SetParent keeps sibling order");
    }

    private static void AlreadyDestroyedObject()
    {
        var owner = new GameObject("already-destroyed");
        UnityEngine.Object.DestroyImmediate(owner);
        var threw = false;
        try { owner.transform.SetParent(null, false); }
        catch (ObjectDisposedException) { threw = true; }
        Expect.That(threw, "already-destroyed SetParent must preserve the old ParentHandle failure");
    }

    private static void NestedReparentKeepsRegistryAccurate()
    {
        RegistryProbe.Entries.Clear();
        var first = NewCanvas("nested-first");
        var requested = NewCanvas("nested-requested");
        var intermediate = NewCanvas("nested-intermediate");
        var owner = new GameObject("nested-owner");
        owner.transform.SetParent(first, false);
        var early = owner.AddComponent<RegistryProbe>();
        var mutator = owner.AddComponent<MoveOnBefore>();
        mutator.Destination = intermediate;
        var late = owner.AddComponent<RegistryProbe>();
        var child = new GameObject("nested-child");
        child.transform.SetParent(owner.transform, false);
        var descendant = child.AddComponent<RegistryProbe>();
        owner.transform.SetParent(requested, false);

        Expect.That(!Contains(first, early) && !Contains(first, late) && !Contains(first, descendant), "old canvas retains no scripts");
        Expect.That(!Contains(intermediate, early) && !Contains(intermediate, late) && !Contains(intermediate, descendant), "intermediate canvas retains no scripts");
        Expect.That(Contains(requested, early) && Contains(requested, late) && Contains(requested, descendant), "only requested canvas lists the moved subtree");
    }

    private static void HandlerMovesToRequestedCanvas()
    {
        RegistryProbe.Entries.Clear();
        var first = NewCanvas("handler-first");
        var requested = NewCanvas("handler-requested");
        var owner = new GameObject("handler-owner");
        owner.transform.SetParent(first, false);
        var early = owner.AddComponent<RegistryProbe>();
        var mutator = owner.AddComponent<MoveOnBefore>();
        mutator.Destination = requested;
        var late = owner.AddComponent<RegistryProbe>();
        var child = new GameObject("handler-child");
        child.transform.SetParent(owner.transform, false);
        var descendant = child.AddComponent<RegistryProbe>();

        owner.transform.SetParent(requested, false);

        Expect.That(owner.transform.parent == requested, "before handler left owner under the requested canvas");
        Expect.That(!Contains(first, early) && !Contains(first, late) && !Contains(first, descendant),
            "old canvas retains no scripts after handler moves to requested canvas");
        Expect.That(Contains(requested, early) && Contains(requested, late) && Contains(requested, descendant),
            "only requested canvas lists every script that heard the before message");
        Expect.That(RegistryProbe.Entries.Where(entry => entry.Value.Contains(early) || entry.Value.Contains(late)
            || entry.Value.Contains(descendant)).All(entry => ReferenceEquals(entry.Key, requested)),
            "no other canvas lists the moved scripts");
    }

    private static void ReparentingHandlersAreBounded()
    {
        var first = NewCanvas("loop-first");
        var intermediate = NewCanvas("loop-intermediate");
        var requested = NewCanvas("loop-requested");
        var owner = new GameObject("loop-owner");
        owner.transform.SetParent(first, false);
        var firstMutator = owner.AddComponent<MoveOnBefore>();
        firstMutator.Destination = intermediate;
        var secondMutator = owner.AddComponent<MoveOnBefore>();
        secondMutator.Destination = first;
        owner.transform.SetParent(requested, false);
        Expect.That(owner.transform.parent == requested, "reparenting before handlers cannot prevent the requested parent");
    }

    private static void DestroyedRequestedParent()
    {
        var oldParent = new GameObject("old-before-parent-destroy");
        var requested = new GameObject("destroy-requested-parent");
        var owner = new GameObject("keeps-old-parent");
        owner.transform.SetParent(oldParent.transform, false);
        var handler = owner.AddComponent<MoveOnBefore>();
        handler.Destination = requested.transform;
        handler.DestroyDestination = true;
        var threw = false;
        try { owner.transform.SetParent(requested.transform, false); }
        catch (ObjectDisposedException) { threw = true; }
        Expect.That(threw, "destroying the requested parent in before handler must refuse the move");
        Expect.That(owner.transform.parent == oldParent.transform, "a destroyed requested parent leaves the old parent unchanged");
    }

    private static void DestroyedParentRestoresCanvasRegistry()
    {
        AssertRefusedMoveRestoresRegistry("destroyed-parent", (owner, requested) =>
        {
            var handler = owner.AddComponent<MoveOnBefore>();
            handler.Destination = requested;
            handler.DestroyDestination = true;
        }, typeof(ObjectDisposedException));
    }

    private static void CyclicParentRestoresCanvasRegistry()
    {
        AssertRefusedMoveRestoresRegistry("cyclic-parent", (owner, requested) =>
            owner.AddComponent<MoveParentUnderSelf>().ParentToMove = requested,
            error => error is DisunityException disunity && disunity.Reason == DisunityErrorReason.InvalidArgument);
    }

    private static void SkewedMoveRestoresCanvasRegistry()
    {
        AssertRefusedMoveRestoresRegistry("skewed-parent", (owner, requested) =>
        {
            requested.localScale = new Vector3(2, 1, 1);
            owner.transform.rotation = Quaternion.Euler(0, 0, 0.7f * (180f / MathF.PI));
        }, error => error is DisunityException disunity && disunity.Reason == DisunityErrorReason.InvalidArgument,
            worldPositionStays: true);
    }

    private static void AssertRefusedMoveRestoresRegistry(string name,
        Action<GameObject, Transform> configure, Type exceptionType) =>
        AssertRefusedMoveRestoresRegistry(name, configure, error => exceptionType.IsInstanceOfType(error));

    private static void AssertRefusedMoveRestoresRegistry(string name,
        Action<GameObject, Transform> configure, Func<Exception, bool> isExpected, bool worldPositionStays = false)
    {
        RegistryProbe.Entries.Clear();
        var canvas = NewCanvas(name + "-canvas");
        var requestedOwner = new GameObject(name + "-requested");
        requestedOwner.AddComponent<Canvas>();
        var requested = requestedOwner.transform;
        var owner = new GameObject(name + "-owner");
        owner.transform.SetParent(canvas, false);
        var top = owner.AddComponent<RegistryProbe>();
        var child = new GameObject(name + "-child");
        child.transform.SetParent(owner.transform, false);
        var descendant = child.AddComponent<RegistryProbe>();
        configure(owner, requested);
        Exception? caught = null;
        try { owner.transform.SetParent(requested, worldPositionStays); }
        catch (Exception error) { caught = error; }
        Expect.That(caught is not null && isExpected(caught), name + " preserves the native refusal");
        Expect.That(owner.transform.parent == canvas, name + " leaves moved object under its original parent");
        Expect.That(Contains(canvas, top) && Contains(canvas, descendant), name + " restores every notified script to its current canvas");
        Expect.That(RegistryProbe.Entries.Where(entry => !ReferenceEquals(entry.Key, canvas))
            .All(entry => !entry.Value.Contains(top) && !entry.Value.Contains(descendant)),
            name + " has no registration under a different canvas");
    }

    private static void HandlerMutations()
    {
        Recorder.Events.Clear();
        var oldParent = new GameObject("old");
        var target = new GameObject("target");
        var alternate = new GameObject("alternate");
        var moving = new GameObject("moving");
        moving.transform.SetParent(oldParent.transform, false);
        var recorder = moving.AddComponent<Recorder>();
        recorder.ExpectedParent = oldParent.transform;
        recorder.ThrowOnBefore = true;
        var second = moving.AddComponent<Recorder>();
        second.ExpectedParent = oldParent.transform;
        moving.transform.SetParent(target.transform, false);
        Expect.That(moving.transform.parent == target.transform, "throwing handler did not prevent move");
        Expect.Equal(2, Recorder.Events.Count(value => value == "before:moving"),
            "a throwing before handler did not prevent the other script");
        Expect.Equal(2, Recorder.Events.Count(value => value == "after:moving"),
            "throwing before handler prevented after callbacks");

        var reparented = new GameObject("reparented");
        reparented.transform.SetParent(oldParent.transform, false);
        var movingRecorder = reparented.AddComponent<Recorder>();
        movingRecorder.ExpectedParent = oldParent.transform;
        movingRecorder.MoveAgain = alternate.transform;
        reparented.transform.SetParent(target.transform, false);
        Expect.That(reparented.transform.parent == target.transform, "outer move did not use current from after reparent handler");

        Recorder.Events.Clear();
        var doomed = new GameObject("doomed");
        doomed.transform.SetParent(oldParent.transform, false);
        var doomedRecorder = doomed.AddComponent<Recorder>();
        doomedRecorder.ExpectedParent = oldParent.transform;
        doomedRecorder.DestroyOnBefore = true;
        doomed.transform.SetParent(target.transform, false);
        Expect.That(!doomed, "the before handler's immediate destruction was lost");
        Expect.That(!Recorder.Events.Any(value => value.StartsWith("after:", StringComparison.Ordinal)),
            "destroying the moved object during before sends no parent-changed message");
    }

    private static void RefusedAndSingularMoves()
    {
        var parent = new GameObject("parent");
        var child = new GameObject("child");
        child.transform.SetParent(parent.transform, false);
        var before = child.AddComponent<Recorder>();
        before.ExpectedParent = parent.transform;
        var threw = false;
        try { parent.transform.SetParent(child.transform, false); }
        catch (Exception) { threw = true; }
        Expect.That(threw, "descendant parent move was not refused");
        Expect.That(!Recorder.Events.Any(value => value == "before:child"), "refused descendant move sent before");

        Recorder.Events.Clear();
        var singular = new GameObject("singular");
        singular.transform.localScale = Vector3.zero;
        var moving = new GameObject("singular-child");
        var watch = moving.AddComponent<Recorder>();
        watch.ExpectedParent = null;
        moving.transform.SetParent(singular.transform, true);
        Expect.That(moving.transform.parent == singular.transform, "SingularParent retry failed");
        Expect.Equal(1, Recorder.Events.Count(value => value == "before:singular-child"), "singular retry sends before once");
        Expect.Equal(1, Recorder.Events.Count(value => value == "after:singular-child"), "singular retry sends changed once");
    }

    private static void CanvasRegistry()
    {
        RegistryProbe.Entries.Clear();
        var first = NewCanvas("first");
        var second = NewCanvas("second");
        var owner = new GameObject("registered");
        owner.transform.SetParent(first.transform, false);
        var probe = owner.AddComponent<RegistryProbe>();
        Expect.That(Contains(first, probe), "initial canvas entry missing");
        owner.transform.SetParent(second.transform, false);
        Expect.That(!Contains(first, probe) && Contains(second, probe), "move to second canvas left a stale first-canvas entry");
        UnityEngine.Object.DestroyImmediate(owner);
        Expect.That(RegistryProbe.Entries.Values.All(entries => !entries.Contains(probe)), "destroyed object remained in registry");

        var detached = new GameObject("detached-registered");
        detached.transform.SetParent(first.transform, false);
        var detachedProbe = detached.AddComponent<RegistryProbe>();
        detached.transform.SetParent(null, false);
        UnityEngine.Object.DestroyImmediate(detached);
        Expect.That(RegistryProbe.Entries.Values.All(entries => !entries.Contains(detachedProbe)), "destroy after leaving any canvas retains no entry");
    }

    private static bool Contains(Transform canvas, RegistryProbe probe) =>
        RegistryProbe.Entries.TryGetValue(canvas, out var entries) && entries.Contains(probe);

    private static Transform NewCanvas(string name)
    {
        var owner = new GameObject(name);
        owner.AddComponent<Canvas>();
        return owner.transform;
    }
}
