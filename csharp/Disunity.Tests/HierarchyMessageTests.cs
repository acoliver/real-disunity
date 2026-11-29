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
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
