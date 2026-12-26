using Disunity.Hosting;
using UnityEngine;

internal static class BeforeParentMessageTests
{
    private sealed class Recorder : MonoBehaviour
    {
        public static readonly List<string> Events = new();
        public Transform? ExpectedParent;
        public Transform? MoveAgain;
        public bool DestroyOnBefore;
        public bool ThrowOnBefore;
        private void OnBeforeTransformParentChanged()
        {
            Events.Add("before:" + name);
            Expect.That(transform.parent == ExpectedParent, "before handler sees the old parent");
            if (ThrowOnBefore) throw new InvalidOperationException("before probe");
            if (MoveAgain is not null) transform.SetParent(MoveAgain, false);
            if (DestroyOnBefore) UnityEngine.Object.DestroyImmediate(gameObject);
        }
        private void OnTransformParentChanged() => Events.Add("after:" + name);
    }

    private sealed class RegistryProbe : MonoBehaviour
    {
        public static readonly List<RegistryProbe> Entries = new();
        private void OnEnable() => Add();
        private void OnBeforeTransformParentChanged() => Entries.Remove(this);
        private void OnTransformParentChanged()
        {
            if (transform.parent?.GetComponentInParent<Canvas>() is not null) Add();
        }
        private void OnDestroy() => Entries.Remove(this);
        private void Add() { if (!Entries.Contains(this)) Entries.Add(this); }
    }

    [ManagedTest("before-parent-message", Library = LibraryUse.Before, InFullRun = true, Order = 24)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            BasicOrderAndEligibility();
            HandlerMutations();
            RefusedAndSingularMoves();
            CanvasRegistry();
        }
        finally { RegistryProbe.Entries.Clear(); DisunityHost.UnloadWorld(); }
        Console.WriteLine("PASS: OnBeforeTransformParentChanged precedes successful parent moves");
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
        below.ExpectedParent = moved.transform;
        moved.transform.SetParent(newParent.transform, false);
        Expect.Sequence(new[] { "before:moved", "before:child", "after:moved", "after:child" }, Recorder.Events,
            "subtree receives before then after in hierarchy order");

        Recorder.Events.Clear();
        moved.transform.SetParent(newParent.transform, false);
        moved.transform.SetSiblingIndex(0);
        Expect.Equal(0, Recorder.Events.Count, "same parent and sibling changes send no parent messages");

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

        var doomed = new GameObject("doomed");
        doomed.transform.SetParent(oldParent.transform, false);
        var doomedRecorder = doomed.AddComponent<Recorder>();
        doomedRecorder.ExpectedParent = oldParent.transform;
        doomedRecorder.DestroyOnBefore = true;
        doomed.transform.SetParent(target.transform, false);
        Expect.That(!doomed, "the before handler's immediate destruction was lost");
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
    }

    private static void CanvasRegistry()
    {
        RegistryProbe.Entries.Clear();
        var first = NewCanvas("first");
        var second = NewCanvas("second");
        var owner = new GameObject("registered");
        owner.transform.SetParent(first.transform, false);
        var probe = owner.AddComponent<RegistryProbe>();
        Expect.That(RegistryProbe.Entries.Contains(probe), "initial canvas entry missing");
        owner.transform.SetParent(second.transform, false);
        Expect.That(RegistryProbe.Entries.Contains(probe), "move to second canvas lost registration");
        owner.transform.SetParent(null, false);
        Expect.That(!RegistryProbe.Entries.Contains(probe), "move out of canvas retained registration");
        UnityEngine.Object.Destroy(owner);
        Expect.That(!RegistryProbe.Entries.Contains(probe), "destroyed object remained in registry");
    }

    private static Transform NewCanvas(string name)
    {
        var owner = new GameObject(name);
        owner.AddComponent<Canvas>();
        return owner.transform;
    }
}
