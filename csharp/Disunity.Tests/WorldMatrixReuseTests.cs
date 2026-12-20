using Disunity.Hosting;
using UnityEngine;

/// <summary>World matrices under a transform whose recorded values change without moving it. In a steady RomeTurn42
/// window 623 of 674 world-matrix recomputations per frame produced the matrix they replaced: an ancestor's revision
/// moved, its local values did not, and every descendant composed its matrix again. A descendant must recompose only
/// when a transform on its chain actually moved, and must still follow every real move.</summary>
internal static class WorldMatrixReuseTests
{
    [ManagedTest("world-matrix-reuse", Library = LibraryUse.Before, InFullRun = true, Order = 230)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            UnmovedAncestorsKeepDescendantMatrices();
            Console.WriteLine("PASS: a write that leaves an ancestor where it was recomposes no descendant matrix");
            MatricesFollowEveryMove();
            Console.WriteLine("PASS: reused world matrices, rotations and scales follow every move on the chain");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void UnmovedAncestorsKeepDescendantMatrices()
    {
        var (root, leaves) = Tree();
        ReadAll(leaves);
        var place = root.localPosition;
        root.localPosition = place + new Vector3(1, 0, 0);
        root.localPosition = place;
        root.localRotation = root.localRotation;
        var before = Transform.MatrixCompositions;
        ReadAll(leaves);
        Expect.That(Transform.MatrixCompositions == before,
            $"reading {leaves.Count} descendants after the root returned to its place composed {Transform.MatrixCompositions - before} matrices");
        root.localPosition = place + new Vector3(0, 2, 0);
        before = Transform.MatrixCompositions;
        ReadAll(leaves);
        Expect.That(Transform.MatrixCompositions > before, "a real move of the root recomposes its descendants");
    }

    private static void MatricesFollowEveryMove()
    {
        var (root, leaves) = Tree();
        var middle = leaves[0].parent!;
        var leaf = leaves[0];
        Check(leaf, "initial");
        root.localPosition = new Vector3(3, 4, 5);
        Check(leaf, "root moved");
        middle.localRotation = Quaternion.Euler(0, 30, 0);
        Check(leaf, "middle turned");
        middle.localRotation = Quaternion.Euler(0, 30, 0);
        Check(leaf, "middle written with the same rotation");
        root.localScale = new Vector3(2, 2, 2);
        Check(leaf, "root scaled");
        root.localScale = Vector3.one;
        root.localPosition = Vector3.zero;
        Check(leaf, "root put back");
        var other = DisunityHost.CreateGameObject().transform;
        other.position = new Vector3(-7, 0, 0);
        middle.SetParent(other, false);
        Check(leaf, "middle moved under another parent with the same local values");
        middle.SetParent(root, false);
        Check(leaf, "middle moved back");
        leaf.localPosition = new Vector3(0, 0, 9);
        Check(leaf, "leaf moved");
    }

    // A root with 20 children and 5 grandchildren under each.
    private static (Transform Root, List<Transform> Leaves) Tree()
    {
        var root = DisunityHost.CreateGameObject().transform;
        root.localRotation = Quaternion.Euler(10, 20, 30);
        var leaves = new List<Transform>();
        for (var i = 0; i < 20; i++)
        {
            var middle = DisunityHost.CreateGameObject().transform;
            middle.SetParent(root, false);
            middle.localPosition = new Vector3(i, 0, 0);
            for (var j = 0; j < 5; j++)
            {
                var leaf = DisunityHost.CreateGameObject().transform;
                leaf.SetParent(middle, false);
                leaf.localPosition = new Vector3(0, j, 1);
                leaves.Add(leaf);
            }
        }
        return (root, leaves);
    }

    private static void ReadAll(List<Transform> leaves)
    {
        foreach (var leaf in leaves) _ = leaf.localToWorldMatrix;
    }

    // Composes the chain from the local values and compares the reused answers with it.
    private static void Check(Transform leaf, string what)
    {
        var expected = Matrix4x4.identity;
        var rotation = Quaternion.identity;
        for (var node = leaf; node is not null; node = node.parent)
        {
            expected = Matrix4x4.TRS(node.localPosition, node.localRotation, node.localScale) * expected;
            rotation = node.localRotation * rotation;
        }
        var actual = leaf.localToWorldMatrix;
        for (var i = 0; i < 16; i++)
            Expect.That(Math.Abs(actual[i] - expected[i]) < 1e-4f, $"{what}: matrix element {i} is {actual[i]}, expected {expected[i]}");
        Expect.That(Quaternion.Angle(leaf.rotation, rotation) < 1e-3f, $"{what}: rotation {leaf.rotation}, expected {rotation}");
        Expect.That((leaf.lossyScale - expected.lossyScale).magnitude < 1e-4f, $"{what}: scale {leaf.lossyScale}, expected {expected.lossyScale}");
    }
}
