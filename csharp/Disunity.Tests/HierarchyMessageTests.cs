using Disunity.Hosting;
using UnityEngine;

/// <summary>A script that defines OnTransformChildrenChanged hears when a child arrives under its object or leaves
/// it, and one that defines OnTransformParentChanged hears when its object, or an object above it, moves to another
/// parent. Old World's UI elements lay out again on these messages; without them a panel keeps the size it had before
/// its rows were added.</summary>
internal static class HierarchyMessageTests
{
    private sealed class Watcher : MonoBehaviour
    {
        public int Children;
        public int Parents;
        private void OnTransformChildrenChanged() => Children++;
        private void OnTransformParentChanged() => Parents++;
    }

    private sealed class ParentMarker : MonoBehaviour { }

    private sealed class ParentCache : MonoBehaviour
    {
        public ParentMarker? Marker;
        public int Enables, Disables, ParentChanges;
        private void OnEnable() { Enables++; ReadParent(); }
        private void OnDisable() => Disables++;
        private void OnTransformParentChanged() { ParentChanges++; ReadParent(); }
        private void ReadParent() => Marker = transform.parent?.GetComponent<ParentMarker>();
    }

    [ManagedTest("HierarchyMessageTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 25)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var left = DisunityHost.CreateGameObject().AddComponent<Watcher>();
            var right = DisunityHost.CreateGameObject().AddComponent<Watcher>();
            var moved = DisunityHost.CreateGameObject().AddComponent<Watcher>();
            var below = DisunityHost.CreateGameObject().AddComponent<Watcher>();
            below.transform.SetParent(moved.transform, false);
            Expect.Equal(1, moved.Children, "a child set under an object is announced to that object");
            Expect.Equal(1, below.Parents, "the child hears that its parent changed");

            moved.transform.SetParent(left.transform, false);
            Expect.Equal(1, left.Children, "the parent an object joins hears that its children changed");
            Expect.Equal(1, moved.Parents, "the moved object hears that its parent changed");
            Expect.Equal(2, below.Parents, "an object below the moved one hears it too");

            moved.transform.SetParent(right.transform, true);
            Expect.Equal(2, left.Children, "the parent an object leaves hears that its children changed");
            Expect.Equal(1, right.Children, "and so does the parent it joins");

            moved.transform.SetParent(right.transform, false);
            Expect.Equal(1, right.Children, "setting the same parent again announces nothing");
            Expect.Equal(2, moved.Parents, "nor does the moved object hear anything");

            var copy = UnityEngine.Object.Instantiate(below.gameObject, right.transform);
            Expect.Equal(2, right.Children, "an object instantiated under a parent is announced to it");
            Expect.That(copy.transform.parent == right.transform, "the copy sits under the parent it was made under");

            right.enabled = false;
            DisunityHost.CreateGameObject().transform.SetParent(right.transform, false);
            Expect.Equal(2, right.Children, "a disabled script is told nothing");

            left.gameObject.SetActive(false);
            DisunityHost.CreateGameObject().transform.SetParent(left.transform, false);
            Expect.Equal(2, left.Children, "a script on an inactive object is told nothing");
            Console.WriteLine("PASS: OnTransformChildrenChanged and OnTransformParentChanged follow script changes to the hierarchy");

            ParentCacheFollowsMove();
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void ParentCacheFollowsMove()
    {
        var active = CacheAfterMove(parentActive: true, childActive: true);
        var inactiveParent = CacheAfterMove(parentActive: false, childActive: true);
        var inactiveChild = CacheAfterMove(parentActive: true, childActive: false);
        Expect.Sequence(
            [("active", true, 1), ("inactive parent", true, 1), ("inactive child", true, 1)],
            new[] { ("active", active.FoundMarker, active.Changes), ("inactive parent", inactiveParent.FoundMarker, inactiveParent.Changes),
                ("inactive child", inactiveChild.FoundMarker, inactiveChild.Changes) },
            "SetParent(true) refreshes the parent cache synchronously (scenario, marker found, notifications)");
        Console.WriteLine("PASS: SetParent(true) refreshes the parent cache even when the move leaves the child inactive");
    }

    private static (bool FoundMarker, int Changes) CacheAfterMove(bool parentActive, bool childActive)
    {
        var parent = new GameObject("Parent", typeof(RectTransform));
        var marker = parent.AddComponent<ParentMarker>();
        parent.SetActive(parentActive);
        var child = new GameObject("Child", typeof(RectTransform));
        var cache = child.AddComponent<ParentCache>();
        Expect.Equal(1, cache.Enables, "AddComponent enables the script on the active root immediately");
        Expect.That(cache.Marker is null, "the root has no parent marker to cache");
        child.SetActive(childActive);

        child.transform.SetParent(parent.transform, true);
        Expect.Equal(parentActive && childActive ? 0 : 1, cache.Disables, "an inactive child has received OnDisable");
        Expect.Equal(1, cache.Enables, "SetParent did not re-enable the child to refresh the cache");
        var result = (cache.Marker == marker, cache.ParentChanges);
        child.transform.SetParent(parent.transform, true);
        parent.SetActive(true);
        child.SetActive(true);
        Expect.Equal(result.ParentChanges, cache.ParentChanges, "same-parent moves and activation send no parent-change callback");
        return result;
    }
}
