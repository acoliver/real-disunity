using Disunity.Hosting;
using UnityEngine;

/// <summary>Component searches through children and parents. Old World's tooltip manager searches a panel's children
/// every frame, so a repeated search into a caller's list must not allocate, and every search must keep its order and
/// its rules for inactive objects.</summary>
internal static class HierarchyQueryWalkTests
{
    private class Probe : MonoBehaviour { }
    private sealed class FineProbe : Probe { }
    private sealed class Absent : MonoBehaviour { }

    [ManagedTest("hierarchy-query-walks", Library = LibraryUse.Before, InFullRun = true, Order = 284)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var tree = Tree();
            RepeatedSearchesAllocateNothing(tree);
            Console.WriteLine("PASS: repeated child and parent searches into a list allocate nothing");
            SearchesMatchAReferenceWalk(tree);
            Console.WriteLine("PASS: child and parent searches keep depth-first sibling order and the inactive rules");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private sealed record Shape(GameObject Root, GameObject Leaf, GameObject Hidden);

    // root
    //   a (Probe)
    //     a1 (Probe, FineProbe)
    //   b (inactive, Probe)
    //     b1 (Probe)
    //   c
    //     c1 (Probe) <- leaf
    private static Shape Tree()
    {
        var root = Node(null, "root");
        root.AddComponent<Probe>();
        var a = Node(root, "a");
        a.AddComponent<Probe>();
        var a1 = Node(a, "a1");
        a1.AddComponent<Probe>();
        a1.AddComponent<FineProbe>();
        var b = Node(root, "b");
        b.AddComponent<Probe>();
        var b1 = Node(b, "b1");
        b1.AddComponent<Probe>();
        b.SetActive(false);
        var c = Node(root, "c");
        var c1 = Node(c, "c1");
        c1.AddComponent<Probe>();
        return new(root, c1, b1);
    }

    private static GameObject Node(GameObject? parent, string name)
    {
        var node = DisunityHost.CreateGameObject();
        node.name = name;
        if (parent != null) node.transform.SetParent(parent.transform, false);
        return node;
    }

    private static void RepeatedSearchesAllocateNothing(Shape tree)
    {
        var colliders = new List<Probe>();
        var transforms = new List<Transform>();
        void Search()
        {
            tree.Root.GetComponentsInChildren(colliders);
            tree.Root.GetComponentsInChildren(true, colliders);
            tree.Leaf.GetComponentsInParent(false, transforms);
            _ = tree.Root.GetComponentInChildren<FineProbe>();
            _ = tree.Leaf.GetComponentInParent<Probe>();
        }
        for (var i = 0; i < 50; i++) Search();
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < 1000; i++) Search();
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Expect.That(allocated < 1024, $"1000 repeated child and parent searches allocated {allocated} bytes");
    }

    private static void SearchesMatchAReferenceWalk(Shape tree)
    {
        foreach (var inactive in new[] { false, true })
        {
            Same(Reference(tree.Root, typeof(Probe), inactive), tree.Root.GetComponentsInChildren<Probe>(inactive), $"children, inactive {inactive}");
            var list = new List<Probe> { tree.Leaf.GetComponent<Probe>()! };
            tree.Root.GetComponentsInChildren(inactive, list);
            Same(Reference(tree.Root, typeof(Probe), inactive), list.ToArray(), $"children into a list, inactive {inactive}");
            Same(Reference(tree.Root, typeof(Component), inactive), tree.Root.GetComponentsInChildren(typeof(Component), inactive), $"every component, inactive {inactive}");
        }
        Same(Reference(tree.Hidden, typeof(Probe), false), tree.Hidden.GetComponentsInChildren<Probe>(), "an inactive caller searches itself");
        Expect.That(ReferenceEquals(tree.Root.GetComponentInChildren<FineProbe>(), tree.Root.transform.Find("a/a1")!.GetComponent<FineProbe>()),
            "first match in children");
        Expect.That(tree.Root.GetComponentInChildren<Absent>() is null, "no match in children");
        Same([tree.Leaf.transform, tree.Leaf.transform.parent!, tree.Root.transform], tree.Leaf.GetComponentsInParent<Transform>(), "parents in order");
        Same([tree.Root.GetComponent<Probe>()!], tree.Hidden.GetComponentsInParent<Probe>(),
            "only parents whose chain to the root is active are searched");
        Same(new Component[] { tree.Hidden.GetComponent<Probe>()!, tree.Hidden.transform.parent!.GetComponent<Probe>()!,
            tree.Root.GetComponent<Probe>()! }, tree.Hidden.GetComponentsInParent<Probe>(true), "parents including inactive");
        Expect.That(ReferenceEquals(tree.Leaf.GetComponentInParent<Probe>(), tree.Leaf.GetComponent<Probe>()), "first match in parents");
    }

    // Depth first in sibling order from the caller, skipping inactive descendants and their subtrees unless asked.
    private static List<Component> Reference(GameObject root, Type type, bool includeInactive)
    {
        var found = new List<Component>();
        void Visit(GameObject node)
        {
            found.AddRange(node.GetComponents(type));
            for (var i = 0; i < node.transform.childCount; i++)
            {
                var child = node.transform.GetChild(i).gameObject;
                if (includeInactive || child.activeSelf) Visit(child);
            }
        }
        Visit(root);
        return found;
    }

    private static void Same<T>(IReadOnlyList<T> expected, IReadOnlyList<T> actual, string what)
    {
        Expect.That(expected.Count == actual.Count, $"{what}: expected {expected.Count} results, got {actual.Count}");
        for (var i = 0; i < expected.Count; i++)
            Expect.That(ReferenceEquals(expected[i], actual[i]), $"{what}: result {i} differs");
    }
}
