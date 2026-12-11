using Disunity.Hosting;
using UnityEngine;
using EngineObject = UnityEngine.Object;

/// <summary>A child leaving because it is destroyed is a change to its parent's children like a child moved away:
/// the parent's scripts that define OnTransformChildrenChanged hear it once, when the child actually leaves (at once
/// for DestroyImmediate, at the frame's cleanup for Destroy), and the handler already sees the smaller child list.
/// Old World's UI lays a panel out again on this message, so a row destroyed at the end of a turn must reach it.</summary>
internal static class ChildDestroyMessageTests
{
    private sealed class Watcher : MonoBehaviour
    {
        public int Children;
        public int ChildCountSeen = -1;
        private void OnTransformChildrenChanged() { Children++; ChildCountSeen = transform.childCount; }
    }

    [ManagedTest("ChildDestroyMessageTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 269)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ImmediateChild();
            DeferredChild();
            GrandchildTellsOnlyItsParent();
            DestroyedParentIsNotTold();
            DeferredThenImmediateTellsOnce();
            Console.WriteLine("PASS: destroying a child tells its parent once, when the child leaves");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static (Watcher Parent, GameObject Child) Pair()
    {
        var parent = DisunityHost.CreateGameObject().AddComponent<Watcher>();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(parent.transform, false);
        DisunityHost.CreateGameObject().transform.SetParent(parent.transform, false);
        parent.Children = 0;
        return (parent, child);
    }

    private static void ImmediateChild()
    {
        var (parent, child) = Pair();
        EngineObject.DestroyImmediate(child);
        Expect.Equal(1, parent.Children, "DestroyImmediate of a child tells its parent at once");
        Expect.Equal(1, parent.ChildCountSeen, "and the handler sees the child gone");
        DisunityHost.Step(0.01f);
        Expect.Equal(1, parent.Children, "and only once, not again at the frame's cleanup");
    }

    private static void DeferredChild()
    {
        var (parent, child) = Pair();
        EngineObject.Destroy(child);
        Expect.Equal(0, parent.Children, "Destroy leaves the child in place until the frame's cleanup");
        DisunityHost.Step(0.01f);
        Expect.Equal(1, parent.Children, "the parent hears once when the cleanup removes the child");
        Expect.Equal(1, parent.ChildCountSeen, "and the handler sees the child gone");
        DisunityHost.Step(0.01f);
        Expect.Equal(1, parent.Children, "and nothing more on later frames");
    }

    private static void GrandchildTellsOnlyItsParent()
    {
        var (top, child) = Pair();
        var middle = child.AddComponent<Watcher>();
        var grandchild = DisunityHost.CreateGameObject();
        grandchild.transform.SetParent(child.transform, false);
        (top.Children, middle.Children) = (0, 0);
        EngineObject.DestroyImmediate(grandchild);
        Expect.Equal(1, middle.Children, "the grandchild's own parent hears it leave");
        Expect.Equal(0, top.Children, "an object further up hears nothing, as for a move");
    }

    private static void DestroyedParentIsNotTold()
    {
        var grand = DisunityHost.CreateGameObject().AddComponent<Watcher>();
        var (parent, _) = Pair();
        parent.transform.SetParent(grand.transform, false);
        grand.Children = 0;
        EngineObject.DestroyImmediate(parent.gameObject);
        Expect.Equal(0, parent.Children, "a destroyed object is not told that its own children went with it");
        Expect.Equal(1, grand.Children, "its parent hears once that it left");
    }

    private static void DeferredThenImmediateTellsOnce()
    {
        var (parent, child) = Pair();
        EngineObject.Destroy(child);
        EngineObject.DestroyImmediate(child);
        DisunityHost.Step(0.01f);
        Expect.Equal(1, parent.Children, "a child destroyed twice in one frame tells its parent once");
    }
}
